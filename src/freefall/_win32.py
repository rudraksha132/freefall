"""Small Win32 helpers shared by the Windows-only backends.

ctypes only: no new dependency, and nothing here is imported on other platforms
except for the shared tag constant (which is plain data).
"""

from __future__ import annotations

import ctypes
import sys

# Marks our own injected events in dwExtraInfo so the input hook can tell
# agent input from real user input, like Quartz's kCGEventSourceUserData tag.
OUR_TAG = 0x05C7D1FE

_DPI_AWARE = False


def ensure_dpi_aware() -> None:
    """Put the process in per-monitor DPI-aware mode (once).

    Display rects, cursor positions and mouse injection then all share the
    same physical virtual-screen pixel space instead of being virtualized by
    Windows at non-100% scaling.
    """
    global _DPI_AWARE
    if _DPI_AWARE or sys.platform != "win32":
        return
    user32 = ctypes.WinDLL("user32", use_last_error=True)
    # Windows 10 1703+ supports per-monitor awareness v2.
    set_context = getattr(user32, "SetProcessDpiAwarenessContext", None)
    if set_context and set_context(ctypes.c_void_p(-4)):
        _DPI_AWARE = True
        return

    # Earlier builds support v1. If the host already set a DPI mode, Windows
    # rejects changes. Verify that the current mode still gives physical pixels.
    shcore = ctypes.WinDLL("shcore", use_last_error=True)
    per_monitor = 2
    if shcore.SetProcessDpiAwareness(per_monitor) != 0:
        current = ctypes.c_int()
        if shcore.GetProcessDpiAwareness(None, ctypes.byref(current)) != 0 or current.value != per_monitor:
            raise RuntimeError("Per-monitor DPI awareness unavailable. Run Freefall in a fresh Python process.")
    _DPI_AWARE = True


def flush_console_input() -> bool:
    """Discard queued keystrokes from the Windows console input buffer."""
    if sys.platform != "win32":
        return True
    kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
    kernel32.GetStdHandle.restype = ctypes.c_void_p
    handle = kernel32.GetStdHandle(-10)  # STD_INPUT_HANDLE
    invalid = (1 << (ctypes.sizeof(ctypes.c_void_p) * 8)) - 1
    if not handle or handle == invalid:
        return False
    mode = ctypes.c_uint32()
    if not kernel32.GetConsoleMode(ctypes.c_void_p(handle), ctypes.byref(mode)):
        return False
    return bool(kernel32.FlushConsoleInputBuffer(ctypes.c_void_p(handle)))


_SE_FILE_OBJECT = 1
_OWNER_SECURITY_INFORMATION = 0x00000001
_DACL_SECURITY_INFORMATION = 0x00000004
_PROTECTED_DACL_SECURITY_INFORMATION = 0x80000000
_ACL_SIZE_INFORMATION = 2
_ACCESS_ALLOWED_ACE_TYPE = 0
_INHERIT_ONLY_ACE = 0x08

_TOKEN_QUERY = 0x0008
_TOKEN_USER = 1

_WIN_LOCAL_SYSTEM_SID = 22
_WIN_BUILTIN_ADMINISTRATORS_SID = 26

_WRITE_MASK = (
    0x00000002  # FILE_WRITE_DATA
    | 0x00000004  # FILE_APPEND_DATA
    | 0x00000040  # FILE_DELETE_CHILD
    | 0x00000100  # FILE_WRITE_ATTRIBUTES
    | 0x00010000  # DELETE
    | 0x00040000  # WRITE_DAC
    | 0x00080000  # WRITE_OWNER
    | 0x10000000  # GENERIC_ALL
    | 0x40000000  # GENERIC_WRITE
)


class _SID_AND_ATTRIBUTES(ctypes.Structure):
    _fields_ = [("Sid", ctypes.c_void_p), ("Attributes", ctypes.c_uint32)]


class _TOKEN_USER_STRUCT(ctypes.Structure):
    _fields_ = [("User", _SID_AND_ATTRIBUTES)]


class _ACL_SIZE_INFO(ctypes.Structure):
    _fields_ = [
        ("AceCount", ctypes.c_uint32),
        ("AclBytesInUse", ctypes.c_uint32),
        ("AclBytesFree", ctypes.c_uint32),
    ]


class _ACE_HEADER(ctypes.Structure):
    _fields_ = [
        ("AceType", ctypes.c_ubyte),
        ("AceFlags", ctypes.c_ubyte),
        ("AceSize", ctypes.c_uint16),
    ]


class _ACCESS_ALLOWED_ACE(ctypes.Structure):
    _fields_ = [
        ("Header", _ACE_HEADER),
        ("Mask", ctypes.c_uint32),
        ("SidStart", ctypes.c_uint32),
    ]


def _win32_current_user_sid(advapi32, kernel32):
    kernel32.GetCurrentProcess.restype = ctypes.c_void_p
    kernel32.LocalFree.argtypes = [ctypes.c_void_p]
    token = ctypes.c_void_p()
    if not advapi32.OpenProcessToken(ctypes.c_void_p(kernel32.GetCurrentProcess()), _TOKEN_QUERY, ctypes.byref(token)):
        return None
    try:
        needed = ctypes.c_uint32(0)
        advapi32.GetTokenInformation(token, _TOKEN_USER, None, 0, ctypes.byref(needed))
        if not needed.value:
            return None
        buf = ctypes.create_string_buffer(needed.value)
        if not advapi32.GetTokenInformation(token, _TOKEN_USER, buf, needed.value, ctypes.byref(needed)):
            return None
        return buf, ctypes.cast(buf, ctypes.POINTER(_TOKEN_USER_STRUCT)).contents.User.Sid
    finally:
        kernel32.CloseHandle(token)


def _well_known_sid(advapi32, sid_type: int):
    size = ctypes.c_uint32(68)
    buf = ctypes.create_string_buffer(size.value)
    if not advapi32.CreateWellKnownSid(sid_type, None, buf, ctypes.byref(size)):
        return None
    return buf, ctypes.addressof(buf)


def _sid_in(advapi32, sid_ptr: int, allowed: list[int]) -> bool:
    return bool(sid_ptr and any(advapi32.EqualSid(ctypes.c_void_p(sid_ptr), ctypes.c_void_p(a)) for a in allowed))


def _check_ntfs_security(path, *, allow_non_owner_read: bool) -> tuple[bool, str]:
    """Verify owner and DACL on NTFS paths via advapi32.GetNamedSecurityInfoW."""
    if sys.platform != "win32":
        return False, "not on Windows"
    advapi32 = ctypes.WinDLL("advapi32", use_last_error=True)
    kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)

    user = _win32_current_user_sid(advapi32, kernel32)
    system_sid = _well_known_sid(advapi32, _WIN_LOCAL_SYSTEM_SID)
    admins_sid = _well_known_sid(advapi32, _WIN_BUILTIN_ADMINISTRATORS_SID)
    if not user or not system_sid or not admins_sid:
        return False, "could not query current Windows SID"
    _user_buf, user_ptr = user
    _sys_buf, sys_ptr = system_sid
    _adm_buf, adm_ptr = admins_sid
    trusted_sids = [user_ptr, sys_ptr, adm_ptr]

    owner_ptr = ctypes.c_void_p()
    dacl_ptr = ctypes.c_void_p()
    sd_ptr = ctypes.c_void_p()
    rc = advapi32.GetNamedSecurityInfoW(
        ctypes.c_wchar_p(str(path)),
        _SE_FILE_OBJECT,
        _OWNER_SECURITY_INFORMATION | _DACL_SECURITY_INFORMATION,
        ctypes.byref(owner_ptr),
        None,
        ctypes.byref(dacl_ptr),
        None,
        ctypes.byref(sd_ptr),
    )
    if rc != 0:
        return False, f"GetNamedSecurityInfoW failed ({rc})"
    try:
        if not owner_ptr.value or not _sid_in(advapi32, owner_ptr.value, trusted_sids):
            return False, "owned by another Windows account"
        if not dacl_ptr.value:
            return False, "no DACL restricts access"
        acl_info = _ACL_SIZE_INFO()
        if not advapi32.GetAclInformation(
            dacl_ptr,
            ctypes.byref(acl_info),
            ctypes.sizeof(acl_info),
            _ACL_SIZE_INFORMATION,
        ):
            return False, "GetAclInformation failed"
        for i in range(acl_info.AceCount):
            ace_ptr = ctypes.c_void_p()
            if not advapi32.GetAce(dacl_ptr, i, ctypes.byref(ace_ptr)) or not ace_ptr.value:
                return False, "GetAce failed"
            header = _ACE_HEADER.from_address(ace_ptr.value)
            if header.AceType != _ACCESS_ALLOWED_ACE_TYPE or (header.AceFlags & _INHERIT_ONLY_ACE):
                continue
            ace = _ACCESS_ALLOWED_ACE.from_address(ace_ptr.value)
            sid_addr = ace_ptr.value + _ACCESS_ALLOWED_ACE.SidStart.offset
            if _sid_in(advapi32, sid_addr, trusted_sids):
                continue
            if not allow_non_owner_read and ace.Mask:
                return False, "other Windows accounts have access"
            if allow_non_owner_read and (ace.Mask & _WRITE_MASK):
                return False, "other Windows accounts can modify this path"
        return True, "NTFS ACL restricted to you and Administrators"
    finally:
        if sd_ptr.value:
            kernel32.LocalFree(sd_ptr)


def is_trusted_path(path) -> bool:
    """True when `path` on Windows is owned by user/SYSTEM/Admins with no other writers."""
    ok, _ = _check_ntfs_security(path, allow_non_owner_read=True)
    return ok


def check_private_acl(path) -> tuple[str, str]:
    """("private" | "shared", reason) for Windows data directories."""
    ok, reason = _check_ntfs_security(path, allow_non_owner_read=False)
    return ("private" if ok else "shared"), reason


def apply_private_acl(path, *, is_dir: bool = False) -> None:
    """Restrict `path` on Windows to current user, SYSTEM, and Administrators."""
    if sys.platform != "win32":
        return
    advapi32 = ctypes.WinDLL("advapi32", use_last_error=True)
    kernel32 = ctypes.WinDLL("kernel32", use_last_error=True)
    user = _win32_current_user_sid(advapi32, kernel32)
    if not user:
        return
    _buf, user_ptr = user
    sid_str = ctypes.c_wchar_p()
    if not advapi32.ConvertSidToStringSidW(ctypes.c_void_p(user_ptr), ctypes.byref(sid_str)):
        return
    try:
        if is_dir:
            sddl = f"D:P(A;OICI;GA;;;SY)(A;OICI;GA;;;BA)(A;OICI;GA;;;{sid_str.value})"
        else:
            sddl = f"D:P(A;;GA;;;SY)(A;;GA;;;BA)(A;;GA;;;{sid_str.value})"
        sd = ctypes.c_void_p()
        if not advapi32.ConvertStringSecurityDescriptorToSecurityDescriptorW(
            ctypes.c_wchar_p(sddl), 1, ctypes.byref(sd), None
        ):
            return
        try:
            dacl = ctypes.c_void_p()
            present = ctypes.c_int(0)
            defaulted = ctypes.c_int(0)
            if advapi32.GetSecurityDescriptorDacl(sd, ctypes.byref(present), ctypes.byref(dacl), ctypes.byref(defaulted)) and present.value:
                advapi32.SetNamedSecurityInfoW(
                    ctypes.c_wchar_p(str(path)),
                    _SE_FILE_OBJECT,
                    _DACL_SECURITY_INFORMATION | _PROTECTED_DACL_SECURITY_INFORMATION,
                    None,
                    None,
                    dacl,
                    None,
                )
        finally:
            if sd.value:
                kernel32.LocalFree(sd)
    finally:
        if sid_str.value:
            kernel32.LocalFree(sid_str)

