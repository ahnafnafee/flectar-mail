#!/usr/bin/env python3
"""Verify native ABI completeness, JNI exports and 16 KiB ELF load alignment."""
import argparse
import os
from pathlib import Path
import re
import shutil
import struct
import subprocess
import tempfile
import zipfile


# The native methods each of the app's Java classes declares. ART looks them up
# by name only when they are first called, so a missing one fails at run time.
NATIVE_METHODS = {
    "FlectarActivity": (
        "nativeGoogleAuthorizationResult",
        "nativeMicrosoftRedirect",
        "nativeDocumentResult",
        "nativeDocumentsResult",
        "nativeDocumentRequestActive",
        "nativeSuspendPdfPreview",
        "nativeTrimMemory",
        "nativeResumed",
        "nativePaused",
        "nativeNotificationOpened",
        "nativeNotificationPermissionAnswered",
    ),
    "GoogleAuthorization": ("nativeResult",),
    "Incoming": ("nativeOpen",),
    "JoinActivity": ("nativeJoin",),
    "NetworkWatch": ("nativeChanged",),
    "MailCheckJob": ("nativeCheck", "nativeStop"),
    "NotificationActionReceiver": ("nativeRespond",),
    "OAuthWebViewActivity": (
        "nativeMatchesRedirect",
        "nativeEmbeddedRequestActive",
        "nativeEmbeddedResult",
    ),
    "QrScanner": ("nativeResult",),
    "ReminderReceiver": ("nativeRemind",),
}

NATIVE_ENTRY = "ANativeActivity_onCreate"
REQUIRED_EXPORTS = {
    NATIVE_ENTRY,
    *(f"Java_com_flectar_mail_{class_name}_{method}"
      for class_name, methods in NATIVE_METHODS.items() for method in methods),
}

# NativeActivity and Java both use the app's single Material Expressive library.
APP_LIBRARY = "libflectar_mail_android.so"
RETIRED_LIBRARIES = {"libflectar_mail_android_look.so", "libflectar_mail_entry.so"}


def readelf(data, table):
    tool = os.environ.get("READELF") or shutil.which("llvm-readelf") or shutil.which("readelf")
    if not tool:
        raise ValueError("JNI verification requires llvm-readelf or readelf (or set READELF)")
    with tempfile.TemporaryDirectory(prefix="flectar-jni-") as directory:
        library = Path(directory) / "library.so"
        library.write_bytes(data)
        return subprocess.run(
            [tool, table, "--wide", str(library)],
            check=True, capture_output=True, text=True,
            env={**os.environ, "LC_ALL": "C"},
        ).stdout


def verify_exports(data, name, required):
    # Inspect the dynamic symbol table: strings or a debug symbol table do not
    # prove that ART can find these functions after release stripping/LTO.
    exported = set()
    for line in readelf(data, "--dyn-syms").splitlines():
        fields = line.split()
        if (len(fields) >= 8 and fields[3] == "FUNC"
                and fields[4] in {"GLOBAL", "WEAK"}
                and fields[5] in {"DEFAULT", "PROTECTED"} and fields[6] != "UND"):
            exported.add(fields[7])
    missing = required - exported
    if missing:
        raise ValueError(f"{name}: missing native exports: {', '.join(sorted(missing))}")


def verify_jni_exports(data, name):
    verify_exports(data, name, REQUIRED_EXPORTS)


def verify_soname(data, name):
    # Keep the identity of the library consistent for the activity and ART.
    expected = name.rsplit("/", 1)[-1]
    found = re.search(r"\(SONAME\).*\[(.*)\]", readelf(data, "--dynamic"))
    if not found or found[1] != expected:
        raise ValueError(
            f"{name}: SONAME is {found[1] if found else 'missing'}, expected {expected}")


def verify_elf(data, name):
    if data[:6] != b"\x7fELF\x02\x01":
        raise ValueError(f"{name}: expected little-endian ELF64")
    offset = struct.unpack_from("<Q", data, 32)[0]
    entry_size, count = struct.unpack_from("<HH", data, 54)
    if entry_size < 56 or count == 0 or offset + count * entry_size > len(data):
        raise ValueError(f"{name}: invalid ELF program headers")
    loads = 0
    for i in range(count):
        entry = offset + i * entry_size
        if struct.unpack_from("<I", data, entry)[0] != 1:
            continue
        file_offset, address = struct.unpack_from("<QQ", data, entry + 8)
        alignment = struct.unpack_from("<Q", data, entry + 48)[0]
        if alignment < 16384 or file_offset % 16384 != address % 16384:
            raise ValueError(f"{name}: PT_LOAD is not aligned for 16 KiB Android pages")
        loads += 1
    if not loads:
        raise ValueError(f"{name}: missing ELF load segments")


def verify_apk(path):
    with zipfile.ZipFile(path) as archive:
        names = set(archive.namelist())
        native_libraries = sorted(name for name in names
                                  if name.startswith("lib/") and name.endswith(".so"))
        if not native_libraries:
            raise ValueError("APK contains no Flectar native application")
        for name in native_libraries:
            if name.rsplit("/", 1)[-1] in RETIRED_LIBRARIES:
                raise ValueError(f"{name}: retired Android look library")
        abis = sorted({name.split("/")[1] for name in native_libraries})
        for abi in abis:
            app = f"lib/{abi}/{APP_LIBRARY}"
            if app not in names:
                raise ValueError(f"{abi}: missing {app}")
            pdfium = f"lib/{abi}/libpdfium.so"
            provenance = f"assets/licenses/PDFium/{abi}/pdfium-licenses/build.json"
            license_name = f"assets/licenses/PDFium/{abi}/pdfium-licenses/LICENSE"
            if not {pdfium, provenance, license_name} <= names:
                raise ValueError(f"{abi}: missing bundled PDFium runtime, provenance or license")
            data = archive.read(app)
            verify_elf(data, app)
            verify_soname(data, app)
            verify_jni_exports(data, app)
        for name in native_libraries:
            if name.rsplit("/", 1)[-1] != APP_LIBRARY:
                verify_elf(archive.read(name), name)
    print("PASS: each ABI includes one Flectar library with its native entry and JNI exports, "
          "and PDFium with its licenses. All libraries support 16 KiB ELF alignment.")


if __name__ == "__main__":
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument("apk")
    verify_apk(parser.parse_args().apk)
