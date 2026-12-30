//! The Windows output devices: listing them, their volume, and which one is the main output.

use windows::Win32::{
    Foundation::PROPERTYKEY,
    Media::Audio::{
        DEVICE_STATE_ACTIVE, ERole, Endpoints::IAudioEndpointVolume, IMMDevice,
        IMMDeviceEnumerator, MMDeviceEnumerator, eConsole, eMultimedia, eRender,
    },
    System::Com::{CLSCTX_ALL, CoCreateInstance, STGM_READ},
    UI::Shell::PropertiesSystem::IPropertyStore,
};
use windows_core::{GUID, HRESULT, HSTRING, IUnknown, IUnknown_Vtbl, PCWSTR, Result, interface};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Kind {
    Bluetooth,
    Headphones,
    Display,
    Speaker,
}

#[derive(Clone, Debug, PartialEq)]
pub struct Device {
    pub id: String,
    /// The hardware, such as "OnePlus Nord Buds 3".
    pub name: String,
    /// What Windows calls the output, such as "Headphones".
    pub label: String,
    pub kind: Kind,
    pub volume: f32,
    pub muted: bool,
    pub main: bool,
}

const fn key(guid: u128, pid: u32) -> PROPERTYKEY {
    PROPERTYKEY {
        fmtid: GUID::from_u128(guid),
        pid,
    }
}
const LABEL: PROPERTYKEY = key(0xa45c254e_df1c_4efd_8020_67d146a850e0, 2);
const ENUMERATOR: PROPERTYKEY = key(0xa45c254e_df1c_4efd_8020_67d146a850e0, 24);
const HARDWARE: PROPERTYKEY = key(0x026e516e_b814_414b_83cd_856d6fef4822, 2);
const FORM_FACTOR: PROPERTYKEY = key(0x1da5d803_d492_4edd_8c23_e0c0ffee7f0e, 0);

fn enumerator() -> Result<IMMDeviceEnumerator> {
    unsafe { CoCreateInstance(&MMDeviceEnumerator, None, CLSCTX_ALL) }
}

pub fn id(device: &IMMDevice) -> Result<String> {
    unsafe {
        let raw = device.GetId()?;
        let id = raw.to_string().unwrap_or_default();
        windows::Win32::System::Com::CoTaskMemFree(Some(raw.0 as _));
        Ok(id)
    }
}

pub fn main_output() -> Result<IMMDevice> {
    unsafe { enumerator()?.GetDefaultAudioEndpoint(eRender, eConsole) }
}

pub fn find(id: &str) -> Result<IMMDevice> {
    unsafe { enumerator()?.GetDevice(&HSTRING::from(id)) }
}

fn text(store: &IPropertyStore, key: &PROPERTYKEY) -> String {
    unsafe { store.GetValue(key) }
        .map(|v| v.to_string())
        .unwrap_or_default()
}

fn kind(bus: &str, form_factor: &str) -> Option<Kind> {
    match (bus, form_factor) {
        // The hands-free output is for calls: mono, and using it ruins the music one.
        ("BTHHFENUM", _) => None,
        (bus, _) if bus.starts_with("BTH") => Some(Kind::Bluetooth),
        (_, "3" | "5") => Some(Kind::Headphones),
        (_, "9") => Some(Kind::Display),
        _ => Some(Kind::Speaker),
    }
}

fn describe(device: &IMMDevice, main: &str) -> Result<Option<Device>> {
    unsafe {
        let store = device.OpenPropertyStore(STGM_READ)?;
        let Some(kind) = kind(&text(&store, &ENUMERATOR), &text(&store, &FORM_FACTOR)) else {
            return Ok(None);
        };
        let volume: IAudioEndpointVolume = device.Activate(CLSCTX_ALL, None)?;
        let id = id(device)?;
        Ok(Some(Device {
            name: text(&store, &HARDWARE),
            label: text(&store, &LABEL),
            kind,
            volume: volume.GetMasterVolumeLevelScalar()?,
            muted: volume.GetMute()?.as_bool(),
            main: id == main,
            id,
        }))
    }
}

/// Every usable output, main one first.
pub fn list() -> Result<Vec<Device>> {
    unsafe {
        // Fails when nothing is connected, which is just an empty list.
        let main = main_output().and_then(|d| id(&d)).unwrap_or_default();
        let all = enumerator()?.EnumAudioEndpoints(eRender, DEVICE_STATE_ACTIVE)?;
        let mut devices: Vec<_> = (0..all.GetCount()?)
            // A device can vanish while it is being read; the next refresh settles it.
            .filter_map(|i| describe(&all.Item(i).ok()?, &main).ok().flatten())
            .collect();
        devices.sort_by(|a, b| (!a.main, &a.name, &a.id).cmp(&(!b.main, &b.name, &b.id)));
        Ok(devices)
    }
}

/// Sets the device's own Windows volume, 0 to 1.
pub fn set_volume(id: &str, volume: f32) -> Result<()> {
    unsafe {
        let control: IAudioEndpointVolume = find(id)?.Activate(CLSCTX_ALL, None)?;
        control.SetMasterVolumeLevelScalar(volume.clamp(0., 1.), std::ptr::null())?;
        control.SetMute(false, std::ptr::null())
    }
}

// Windows has no documented way to change the default output. This is the interface its own
// Sound settings use, unchanged since Windows 7. Only the last method is called.
#[interface("f8679f50-850a-41cf-9c72-430f290290c8")]
unsafe trait IPolicyConfig: IUnknown {
    fn _get_mix_format(&self) -> HRESULT;
    fn _get_device_format(&self) -> HRESULT;
    fn _reset_device_format(&self) -> HRESULT;
    fn _set_device_format(&self) -> HRESULT;
    fn _get_processing_period(&self) -> HRESULT;
    fn _set_processing_period(&self) -> HRESULT;
    fn _get_share_mode(&self) -> HRESULT;
    fn _set_share_mode(&self) -> HRESULT;
    fn _get_property_value(&self) -> HRESULT;
    fn _set_property_value(&self) -> HRESULT;
    fn set_default_endpoint(&self, id: PCWSTR, role: ERole) -> HRESULT;
}

/// Makes this the Windows default output. The default for calls is left alone.
pub fn set_main(id: &str) -> Result<()> {
    const POLICY_CONFIG: GUID = GUID::from_u128(0x870af99c_171d_4f9e_af0d_e63df40c2bc9);
    let id = HSTRING::from(id);
    unsafe {
        let policy: IPolicyConfig = CoCreateInstance(&POLICY_CONFIG, None, CLSCTX_ALL)?;
        for role in [eConsole, eMultimedia] {
            policy
                .set_default_endpoint(PCWSTR(id.as_ptr()), role)
                .ok()?;
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn hands_free_is_hidden_and_bluetooth_wins_over_shape() {
        assert_eq!(kind("BTHHFENUM", "5"), None);
        assert_eq!(kind("BTHENUM", "3"), Some(Kind::Bluetooth));
        assert_eq!(kind("INTELAUDIO", "3"), Some(Kind::Headphones));
        assert_eq!(kind("HDAUDIO", "9"), Some(Kind::Display));
        assert_eq!(kind("HDAUDIO", "1"), Some(Kind::Speaker));
    }
}
