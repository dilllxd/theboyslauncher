"""Read the linked PE resources, not a loose source manifest. Windows CI only."""
import ctypes
from ctypes import wintypes as w
from pathlib import Path
import sys
import struct
import xml.etree.ElementTree as ET

def validate(data):
    root = ET.fromstring(data)
    ns = {"a": "urn:schemas-microsoft-com:asm.v1",
          "t": "urn:schemas-microsoft-com:asm.v3",
          "c": "urn:schemas-microsoft-com:compatibility.v1",
          "s": "http://schemas.microsoft.com/SMI/2016/WindowsSettings"}
    dep = root.find("a:dependency/a:dependentAssembly/a:assemblyIdentity", ns)
    assert dep is not None and dep.get("name") == "Microsoft.Windows.Common-Controls"
    assert dep.get("version") == "6.0.0.0"
    assert dep.get("publicKeyToken") == "6595b64144ccf1df"
    privilege = root.find(".//t:requestedExecutionLevel", ns)
    assert privilege is not None and privilege.get("level") == "asInvoker"
    assert root.find(".//s:dpiAwareness", ns).text == "PerMonitorV2"
    assert root.find(".//s:longPathAware", ns).text == "true"
    assert root.find(".//c:supportedOS", ns).get("Id") == "{8e0f7a12-bfb3-4fe8-b9a5-48fd50a15a9a}"

def validate_gui_subsystem(data):
    assert data[:2] == b"MZ", "Not a PE executable"
    pe = struct.unpack_from("<I", data, 0x3c)[0]
    assert data[pe:pe + 4] == b"PE\0\0", "Missing PE signature"
    subsystem = struct.unpack_from("<H", data, pe + 24 + 68)[0]
    assert subsystem == 2, f"Expected Windows GUI subsystem 2, found {subsystem} (console is 3)"

def verify(path):
    validate_gui_subsystem(Path(path).read_bytes())
    dll = ctypes.WinDLL("kernel32", use_last_error=True)
    dll.LoadLibraryExW.argtypes = [w.LPCWSTR, w.HANDLE, w.DWORD]
    dll.LoadLibraryExW.restype = w.HMODULE
    dll.FindResourceW.argtypes = [w.HMODULE, ctypes.c_void_p, ctypes.c_void_p]
    dll.FindResourceW.restype = w.HANDLE
    dll.SizeofResource.argtypes = [w.HMODULE, w.HANDLE]
    dll.SizeofResource.restype = w.DWORD
    dll.LoadResource.argtypes = [w.HMODULE, w.HANDLE]
    dll.LoadResource.restype = w.HANDLE
    dll.LockResource.argtypes = [w.HANDLE]
    dll.LockResource.restype = ctypes.c_void_p
    dll.FreeLibrary.argtypes = [w.HMODULE]
    handle = dll.LoadLibraryExW(str(Path(path).resolve()), None, 2)
    if not handle:
        raise ctypes.WinError(ctypes.get_last_error())
    try:
        resources = {}
        for name, kind in [("manifest", 24), ("icon", 14), ("version", 16)]:
            resource = dll.FindResourceW(handle, 1, kind)
            assert resource, f"Missing PE {name} resource 1"
            size = dll.SizeofResource(handle, resource)
            address = dll.LockResource(dll.LoadResource(handle, resource))
            assert address and size
            resources[name] = ctypes.string_at(address, size)
        validate(resources["manifest"])
        print(resources["manifest"].decode("utf-8"))
        print("PASS linked PE GUI subsystem, manifest, common-controls v6, icon and version resources")
    finally:
        dll.FreeLibrary(handle)

if __name__ == "__main__":
    verify(sys.argv[1])
