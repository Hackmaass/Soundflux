"""Compiles GPUI's shaders with the compiler built into Windows, for PCs without the Windows SDK.

Usage: python scripts/shaders.py <path to gpui_renderer_d3d11>/src/shaders.hlsl <output folder>
Then set GPUI_SHADERS_DIR to the output folder before building.
"""
import ctypes, pathlib, sys

STAGES = {"vs": "vertex", "ps": "fragment"}
MODULES = ("quad opaque_quad shadow path_tile underline monochrome_sprite "
           "subpixel_sprite polychrome_sprite").split()
STANDARD_INCLUDE = ctypes.c_void_p(1)
OPTIMIZE = 1 << 15  # the same as fxc /O3

d3d = ctypes.WinDLL("D3DCompiler_47.dll")
source, out = pathlib.Path(sys.argv[1]).resolve(), pathlib.Path(sys.argv[2])
out.mkdir(parents=True, exist_ok=True)


def blob_bytes(blob):
    table = ctypes.cast(blob, ctypes.POINTER(ctypes.POINTER(ctypes.c_void_p))).contents
    pointer = ctypes.WINFUNCTYPE(ctypes.c_void_p, ctypes.c_void_p)(table[3])
    size = ctypes.WINFUNCTYPE(ctypes.c_size_t, ctypes.c_void_p)(table[4])
    return ctypes.string_at(pointer(blob), size(blob))


for module in MODULES:
    for suffix, stage in STAGES.items():
        code, errors = ctypes.c_void_p(), ctypes.c_void_p()
        result = d3d.D3DCompileFromFile(
            ctypes.c_wchar_p(str(source)), None, STANDARD_INCLUDE,
            f"{module}_{stage}".encode(), f"{suffix}_4_1".encode(), OPTIMIZE, 0,
            ctypes.byref(code), ctypes.byref(errors))
        if result < 0:
            sys.exit(f"{module}_{stage}: {blob_bytes(errors).decode() if errors else hex(result & 0xffffffff)}")
        (out / f"{module}_{suffix}.cso").write_bytes(blob_bytes(code))
