//! The one window: every output with its switch, volume and Bluetooth latency.

use std::{
    collections::{HashMap, HashSet},
    sync::mpsc::Sender,
    time::{Duration, Instant},
};

use gpui_kit::{
    AppContext as _, Context, Entity, InteractiveElement as _, IntoElement, ParentElement as _,
    Render, SharedString, StatefulInteractiveElement as _, Styled as _, Subscription, Window,
    assets::IconName,
    component::{
        ActiveTheme as _, Icon, Selectable as _, Sizable as _, StyledExt as _, TitleBar,
        button::{Button, ButtonVariants as _},
        h_flex,
        slider::{Slider, SliderEvent, SliderState},
        switch::Switch,
        v_flex,
    },
    div,
    prelude::FluentBuilder as _,
};

use crate::{
    devices::{self, Device, Kind},
    engine::{Failures, Output},
    settings::{DEFAULT_LATENCY_MS, Settings},
    startup,
    sync::delay_ms,
    tone::Tone,
};

const MAX_LATENCY_MS: f32 = 500.;
const MAX_TONE_DB: f32 = 12.;

struct Sliders {
    volume: Entity<SliderState>,
    latency: Entity<SliderState>,
    bass: Entity<SliderState>,
    treble: Entity<SliderState>,
    _subscriptions: [Subscription; 4],
}

pub struct Mixer {
    settings: Settings,
    engine: Sender<Vec<Output>>,
    failures: Failures,
    sent: Vec<Output>,
    devices: Vec<Device>,
    sliders: HashMap<String, Sliders>,
    /// The last thing that went wrong outside playback.
    problem: Option<String>,
    volume_changed: Instant,
    starts_with_windows: bool,
    settings_open: bool,
    /// Devices whose enhancements are unfolded.
    enhancing: HashSet<String>,
}

impl Mixer {
    pub fn new(settings: Settings, engine: Sender<Vec<Output>>, failures: Failures) -> Self {
        Self {
            settings,
            engine,
            failures,
            sent: Vec::new(),
            devices: Vec::new(),
            sliders: HashMap::new(),
            problem: None,
            volume_changed: Instant::now(),
            starts_with_windows: startup::enabled(),
            settings_open: false,
            enhancing: HashSet::new(),
        }
    }

    pub fn keeps_playing(&self) -> bool {
        self.settings.keep_playing
    }

    /// Follows devices and volumes as they change in Windows.
    pub fn watch(&self, window: &Window, cx: &mut Context<Self>) {
        cx.spawn_in(window, async move |this, cx| {
            loop {
                let asked = Instant::now();
                let found = cx.background_spawn(async { devices::list() }).await;
                let alive = this.update_in(cx, |this, window, cx| match found {
                    Ok(devices) => this.show(devices, asked, window, cx),
                    Err(e) => {
                        this.problem =
                            Some(format!("Couldn’t read the audio devices. {}", e.message()));
                        cx.notify();
                    }
                });
                if alive.is_err() {
                    return;
                }
                cx.background_executor().timer(Duration::from_secs(1)).await;
            }
        })
        .detach();
    }

    /// Takes a list of devices that was asked for at `asked`.
    pub fn show(
        &mut self,
        devices: Vec<Device>,
        asked: Instant,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) {
        // When the main output moves, the old one should keep playing if sound was being shared.
        let old_main = self.main().map(|d| d.id.clone());
        let new_main = devices.iter().find(|d| d.main).map(|d| d.id.clone());
        if let (Some(old), Some(new)) = (old_main, new_main)
            && old != new
            && !self.sent.is_empty()
        {
            self.settings.on.insert(old);
            self.save();
        }

        for device in &devices {
            if !self.sliders.contains_key(&device.id) {
                let sliders = self.sliders_for(device, cx);
                self.sliders.insert(device.id.clone(), sliders);
            }
            // A list older than the user's last drag would pull the thumb back.
            if asked > self.volume_changed {
                let percent = (device.volume * 100.).round();
                self.sliders[&device.id].volume.update(cx, |slider, cx| {
                    if slider.value().end() != percent {
                        slider.set_value(percent, window, cx);
                    }
                });
            }
        }
        self.devices = devices;
        self.play();
        cx.notify();
    }

    fn sliders_for(&self, device: &Device, cx: &mut Context<Self>) -> Sliders {
        let volume = cx.new(|_| {
            SliderState::new()
                .min(0.)
                .max(100.)
                .step(1.)
                .default_value((device.volume * 100.).round())
        });
        let latency = cx.new(|_| {
            SliderState::new()
                .min(0.)
                .max(MAX_LATENCY_MS)
                .step(5.)
                .default_value(self.latency(device) as f32)
        });
        let id = device.id.clone();
        let on_volume = cx.subscribe(&volume, move |this, _, event, cx| {
            if let SliderEvent::Change(value) = event {
                this.volume_changed = Instant::now();
                let result = devices::set_volume(&id, value.end() / 100.);
                this.report("Couldn’t change the volume.", result);
                if let Some(device) = this.devices.iter_mut().find(|d| d.id == id) {
                    device.muted = false;
                }
                cx.notify();
            }
        });
        let id = device.id.clone();
        let on_latency = cx.subscribe(&latency, move |this, _, event, cx| match event {
            SliderEvent::Change(value) => {
                this.settings
                    .latency_ms
                    .insert(id.clone(), value.end() as u32);
                this.play();
                cx.notify();
            }
            SliderEvent::Release(_) => this.save(),
        });
        let (bass, on_bass) = self.tone_slider(device, |tone| &mut tone.bass_db, cx);
        let (treble, on_treble) = self.tone_slider(device, |tone| &mut tone.treble_db, cx);
        Sliders {
            volume,
            latency,
            bass,
            treble,
            _subscriptions: [on_volume, on_latency, on_bass, on_treble],
        }
    }

    fn tone_slider(
        &self,
        device: &Device,
        part: fn(&mut Tone) -> &mut i32,
        cx: &mut Context<Self>,
    ) -> (Entity<SliderState>, Subscription) {
        let id = device.id.clone();
        let now = *part(&mut self.settings.tone.get(&id).copied().unwrap_or_default());
        let slider = cx.new(|_| {
            SliderState::new()
                .min(-MAX_TONE_DB)
                .max(MAX_TONE_DB)
                .step(1.)
                .default_value(now as f32)
        });
        let subscription = cx.subscribe(&slider, move |this, _, event, cx| match event {
            SliderEvent::Change(value) => {
                *part(this.settings.tone.entry(id.clone()).or_default()) = value.end() as i32;
                this.play();
                cx.notify();
            }
            SliderEvent::Release(_) => this.save(),
        });
        (slider, subscription)
    }

    fn main(&self) -> Option<&Device> {
        self.devices.iter().find(|d| d.main)
    }

    fn is_on(&self, device: &Device) -> bool {
        device.main || self.settings.on.contains(&device.id)
    }

    fn latency(&self, device: &Device) -> u32 {
        if device.kind != Kind::Bluetooth {
            return 0;
        }
        self.settings
            .latency_ms
            .get(&device.id)
            .copied()
            .unwrap_or(DEFAULT_LATENCY_MS)
    }

    /// Tells the engine what to play, if that changed.
    fn play(&mut self) {
        let main_latency = self.main().map_or(0, |d| self.latency(d));
        let outputs: Vec<_> = self
            .devices
            .iter()
            .filter(|d| !d.main && self.is_on(d))
            .map(|d| Output {
                id: d.id.clone(),
                delay_ms: delay_ms(main_latency, self.latency(d)),
                tone: self.settings.tone.get(&d.id).copied().unwrap_or_default(),
            })
            .collect();
        if outputs != self.sent {
            let _ = self.engine.send(outputs.clone()); // the engine outlives the window
            self.sent = outputs;
        }
    }

    fn save(&mut self) {
        let result = self.settings.save();
        self.report("Couldn’t save your settings.", result);
    }

    fn report<E: std::fmt::Display>(&mut self, what: &str, result: Result<(), E>) {
        self.problem = result.err().map(|e| format!("{what} {e}"));
    }

    fn switch(&mut self, id: &str, on: bool, cx: &mut Context<Self>) {
        if on {
            self.settings.on.insert(id.into());
        } else {
            self.settings.on.remove(id);
        }
        self.save();
        self.play();
        cx.notify();
    }

    fn make_main(&mut self, id: &str, cx: &mut Context<Self>) {
        self.report("Couldn’t change the main output.", devices::set_main(id));
        cx.notify();
    }

    fn enhancements(&self, device: &Device, cx: &mut Context<Self>) -> impl IntoElement {
        let body = v_flex().gap_3();
        if device.main {
            return body.child(
                h_flex()
                    .pl_7()
                    .gap_3()
                    .text_sm()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_color(cx.theme().muted_foreground)
                            .child("Windows plays the main output itself, so its enhancements are in Windows."),
                    )
                    .child(
                        Button::new("windows-sound")
                            .small()
                            .label("Sound settings…")
                            .on_click(|_, _, cx| cx.open_url("ms-settings:sound")),
                    ),
            );
        }
        let sliders = &self.sliders[&device.id];
        let row = |name, state: &Entity<SliderState>| {
            let db = state.read(cx).value().end();
            let value = if db == 0. {
                "0 dB".into()
            } else {
                format!("{db:+} dB")
            };
            Self::slider_row(name, device, state, value).into_any_element()
        };
        body.child(row("Bass", &sliders.bass))
            .child(row("Treble", &sliders.treble))
    }

    fn settings_panel(&self, cx: &mut Context<Self>) -> impl IntoElement {
        let row = |title: &'static str, detail: &'static str, switch: Switch| {
            h_flex()
                .gap_3()
                .child(
                    v_flex()
                        .flex_1()
                        .min_w_0()
                        .child(div().text_sm().font_medium().child(title))
                        .child(
                            div()
                                .text_sm()
                                .text_color(cx.theme().muted_foreground)
                                .child(detail),
                        ),
                )
                .child(switch.accessibility_label(title))
        };
        v_flex()
            .px_4()
            .py_3()
            .gap_3()
            .border_t_1()
            .border_color(cx.theme().border)
            .bg(cx.theme().muted)
            .child(row(
                "Start with Windows",
                "Starts in the notification area with the same outputs on.",
                Switch::new("start-with-windows")
                    .checked(self.starts_with_windows)
                    .on_change(cx.listener(|this, on, _, cx| {
                        this.report("Couldn’t change the startup setting.", startup::set(*on));
                        this.starts_with_windows = startup::enabled();
                        cx.notify();
                    })),
            ))
            .child(row(
                "Keep playing when closed",
                "Closing hides the window in the notification area.",
                Switch::new("keep-playing")
                    .checked(self.settings.keep_playing)
                    .on_change(cx.listener(|this, on, _, cx| {
                        this.settings.keep_playing = *on;
                        this.save();
                        cx.notify();
                    })),
            ))
    }

    fn summary(&self) -> SharedString {
        match (self.main(), self.sent.len()) {
            (None, _) => "No outputs found. Connect headphones or speakers.".into(),
            (Some(_), 0) if self.devices.len() == 1 => {
                "Connect another output to share the sound.".into()
            }
            (Some(main), 0) => format!(
                "Only {} is playing. Switch on another output to share the sound.",
                main.name
            )
            .into(),
            (Some(_), n) => match n + 1 - self.failures.lock().unwrap().len().min(n) {
                1 => "Playing on 1 output".into(),
                n => format!("Playing on {n} outputs").into(),
            },
        }
    }

    fn slider_row(
        name: &'static str,
        device: &Device,
        state: &Entity<SliderState>,
        value: String,
    ) -> impl IntoElement {
        // Indented by the icon and its gap, so it lines up with the device name.
        h_flex()
            .pl_7()
            .gap_3()
            .text_sm()
            .child(div().w_16().flex_shrink_0().child(name))
            .child(
                div().flex_1().child(
                    Slider::new(state).accessibility_label(format!("{name}, {}", device.name)),
                ),
            )
            .child(div().w_16().flex_shrink_0().text_right().child(value))
    }

    fn row(&self, device: &Device, cx: &mut Context<Self>) -> impl IntoElement {
        let muted = cx.theme().muted_foreground;
        let on = self.is_on(device);
        let failure = self
            .failures
            .lock()
            .unwrap()
            .get(&device.id)
            .cloned()
            .filter(|_| on && !device.main);
        let late = self
            .latency(device)
            .saturating_sub(self.main().map_or(0, |d| self.latency(d)));
        let sliders = &self.sliders[&device.id];
        let icon = match device.kind {
            Kind::Bluetooth => IconName::Bluetooth,
            Kind::Headphones => IconName::Headphones,
            Kind::Display => IconName::Monitor,
            Kind::Speaker => IconName::Speaker,
        };
        let label = if device.main {
            format!("{}, main output", device.label)
        } else {
            device.label.clone()
        };
        let volume = if device.muted {
            "Muted".to_string()
        } else {
            format!("{}%", sliders.volume.read(cx).value().end())
        };

        v_flex()
            .id(SharedString::from(format!("device-{}", device.id)))
            .px_4()
            .py_3()
            .gap_3()
            .border_t_1()
            .border_color(cx.theme().border)
            .child(
                h_flex()
                    .gap_3()
                    .child(Icon::new(icon).text_color(if on {
                        cx.theme().foreground
                    } else {
                        muted
                    }))
                    .child(
                        v_flex()
                            .flex_1()
                            .min_w_0()
                            .child(div().truncate().font_medium().child(device.name.clone()))
                            .child(div().truncate().text_sm().text_color(muted).child(label)),
                    )
                    .when(on, |header| {
                        let id = device.id.clone();
                        header.child(
                            Button::new(SharedString::from(format!("enhance-{id}")))
                                .ghost()
                                .small()
                                .icon(IconName::SlidersHorizontal)
                                .tooltip("Sound enhancements")
                                .accessibility_label(format!("Sound enhancements, {}", device.name))
                                .selected(self.enhancing.contains(&id))
                                .on_click(cx.listener(move |this, _, _, cx| {
                                    if !this.enhancing.remove(&id) {
                                        this.enhancing.insert(id.clone());
                                    }
                                    cx.notify();
                                })),
                        )
                    })
                    .when(!device.main, |header| {
                        let id = device.id.clone();
                        header.child(
                            Switch::new(SharedString::from(format!("switch-{id}")))
                                .checked(on)
                                .accessibility_label(format!("Play on {}", device.name))
                                .on_change(
                                    cx.listener(move |this, on, _, cx| this.switch(&id, *on, cx)),
                                ),
                        )
                    }),
            )
            .when(on, |row| {
                row.child(Self::slider_row("Volume", device, &sliders.volume, volume))
                    .when(device.kind == Kind::Bluetooth, |row| {
                        let value = format!("{} ms", self.latency(device));
                        row.child(Self::slider_row("Latency", device, &sliders.latency, value))
                    })
            })
            .when(on && self.enhancing.contains(&device.id), |row| {
                row.child(self.enhancements(device, cx))
            })
            .when(on && late > 0 && failure.is_none(), |row| {
                let id = device.id.clone();
                row.child(
                    h_flex()
.pl_7()
                        .gap_3()
                        .text_sm()
                        .child(div().flex_1().min_w_0().text_color(muted).child(format!(
                            "Plays {late} ms late. Make it the main output and the others will wait for it."
                        )))
                        .child(
                            Button::new(SharedString::from(format!("main-{id}")))
                                .small()
                                .label("Make main")
                                .on_click(
                                    cx.listener(move |this, _, _, cx| this.make_main(&id, cx)),
                                ),
                        ),
                )
            })
            .when_some(failure, |row, failure| {
                row.child(div()
.pl_7().text_sm().text_color(cx.theme().danger).child(failure))
            })
    }
}

impl Render for Mixer {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let devices = self.devices.clone();
        let rows: Vec<_> = devices
            .iter()
            .map(|d| self.row(d, cx).into_any_element())
            .collect();
        v_flex()
            .size_full()
            .bg(cx.theme().background)
            .text_color(cx.theme().foreground)
            .child(TitleBar::new().child("Soundflux"))
            .child(
                h_flex()
                    .px_4()
                    .py_3()
                    .gap_3()
                    .child(
                        div()
                            .flex_1()
                            .min_w_0()
                            .text_sm()
                            .text_color(cx.theme().muted_foreground)
                            .child(self.summary()),
                    )
                    .child(
                        Button::new("settings")
                            .ghost()
                            .small()
                            .icon(IconName::Settings)
                            .tooltip("Settings")
                            .accessibility_label("Settings")
                            .selected(self.settings_open)
                            .on_click(cx.listener(|this, _, _, cx| {
                                this.settings_open = !this.settings_open;
                                cx.notify();
                            })),
                    ),
            )
            .when(self.settings_open, |view| {
                view.child(self.settings_panel(cx))
            })
            .when_some(self.problem.clone(), |view, problem| {
                view.child(
                    div()
                        .px_4()
                        .pb_3()
                        .text_sm()
                        .text_color(cx.theme().danger)
                        .child(problem),
                )
            })
            .child(
                div()
                    .id("devices")
                    .flex_1()
                    .min_h_0()
                    .overflow_y_scroll()
                    .children(rows),
            )
    }
}

#[cfg(test)]
mod tests {
    use std::sync::mpsc;

    use gpui_kit::{
        MouseButton, TestAppContext, WindowOptions, point,
        test::{TestEventExt as _, TestQueryExt as _, TestWindowExt as _},
    };

    use super::*;

    fn device(id: &str, kind: Kind, main: bool) -> Device {
        Device {
            id: id.into(),
            name: id.into(),
            label: "Headphones".into(),
            kind,
            volume: 0.5,
            muted: false,
            main,
        }
    }

    #[gpui_kit::test]
    async fn switching_and_latency_reach_the_engine(cx: &mut TestAppContext) {
        cx.update(gpui_kit::init);
        let (tx, engine) = mpsc::channel();
        let (window, mixer) = cx
            .update(|cx| {
                gpui_kit::open_window(WindowOptions::default(), cx, |_, cx| {
                    cx.new(|_| Mixer::new(Settings::default(), tx, Failures::default()))
                })
            })
            .await
            .unwrap();
        let out = |id: &str, delay_ms| {
            vec![Output {
                id: id.into(),
                delay_ms,
                tone: Tone::default(),
            }]
        };

        cx.update_window(window, |_, window, cx| {
            let buds_main = vec![
                device("buds", Kind::Bluetooth, true),
                device("wired", Kind::Headphones, false),
            ];
            mixer.update(cx, |m, cx| m.show(buds_main, Instant::now(), window, cx));
            window.render_frame(cx);
            assert!(
                engine.try_recv().is_err(),
                "nothing plays until it is switched on"
            );

            // The wired pair waits for the Bluetooth main output.
            window.click("switch-wired", cx);
            assert_eq!(engine.try_recv().unwrap(), out("wired", DEFAULT_LATENCY_MS));

            let track = window.find_by_label("Latency, buds").bounds().center();
            window.pointer_down(track, MouseButton::Left, cx);
            window.pointer_up(track, MouseButton::Left, cx);
            window.press("right", cx);
        })
        .unwrap();

        // Slider events arrive once the update above has ended.
        cx.update_window(window, |_, window, cx| {
            let sent = engine.try_iter().last().unwrap();
            assert_eq!(sent[0].delay_ms % 5, 0);
            assert_ne!(sent[0].delay_ms, DEFAULT_LATENCY_MS);

            // Windows moves the main output: the old one keeps playing, and is flagged as late.
            let wired_main = vec![
                device("wired", Kind::Headphones, true),
                device("buds", Kind::Bluetooth, false),
            ];
            mixer.update(cx, |m, cx| m.show(wired_main, Instant::now(), window, cx));
            window.render_frame(cx);
            assert_eq!(engine.try_iter().last().unwrap(), out("buds", 0));
            assert!(window.try_find("main-buds").is_some());

            // Enhancements reach the engine for a copied output, and only show when asked for.
            assert!(window.try_find_by_label("Bass, buds").is_none());
            window.click("enhance-buds", cx);
            // The middle is 0 dB, where it already is.
            let track = window.find_by_label("Bass, buds").bounds();
            let track = track.origin + point(track.size.width * 0.75, track.size.height / 2.);
            window.pointer_down(track, MouseButton::Left, cx);
            window.pointer_up(track, MouseButton::Left, cx);
            window.press("right", cx);
        })
        .unwrap();

        cx.update_window(window, |_, window, cx| {
            let sent = engine.try_iter().last().unwrap();
            assert!(sent[0].tone.bass_db > 0 && sent[0].tone.treble_db == 0);

            window.click("settings", cx);
            window.click("keep-playing", cx);
            assert!(!mixer.read(cx).keeps_playing());

            window.click("switch-buds", cx);
            assert_eq!(engine.try_iter().last().unwrap(), vec![]);
        })
        .unwrap();
    }
}
