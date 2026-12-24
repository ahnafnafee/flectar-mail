/* Real Win32 exe wrapper around NDK clang.exe, prepending --target.
   Rust's linker and cc crate exec the compiler directly (os error 193
   on the NDK's bash scripts). Built by build-android-release-local.ps1. */
#include <windows.h>
#include <stdio.h>

int main(int argc, char **argv) {
    char cmdline[MAX_PATH * 4];
    /* argv[0] is the wrapper; clang.exe sits beside it. */
    char dir[MAX_PATH];
    GetModuleFileNameA(NULL, dir, sizeof(dir));
    char *slash = strrchr(dir, '\\');
    if (slash) *slash = 0;
    /* Find clang.exe beside the wrapper, else in the NDK bin dir. */
    char clang_path[MAX_PATH];
    snprintf(clang_path, sizeof(clang_path), "%s\\clang.exe", dir);
    if (GetFileAttributesA(clang_path) == INVALID_FILE_ATTRIBUTES) {
        char *ndk = getenv("ANDROID_NDK_HOME");
        if (ndk) {
            snprintf(clang_path, sizeof(clang_path),
                     "%s\\toolchains\\llvm\\prebuilt\\windows-x86_64\\bin\\clang.exe", ndk);
        }
    }
    /* Build: "clang.exe" --target=aarch64-linux-android26 <args...> */
    strcpy(cmdline, "\"");
    strcat(cmdline, clang_path);
    strcat(cmdline, "\" --target=aarch64-linux-android26");
    for (int i = 1; i < argc; i++) {
        strcat(cmdline, " ");
        if (strchr(argv[i], ' ') || strchr(argv[i], '\t')) {
            strcat(cmdline, "\"");
            strcat(cmdline, argv[i]);
            strcat(cmdline, "\"");
        } else {
            strcat(cmdline, argv[i]);
        }
    }
    STARTUPINFOA si = {sizeof(si)};
    PROCESS_INFORMATION pi = {0};
    if (!CreateProcessA(NULL, cmdline, NULL, NULL, TRUE, 0, NULL, NULL, &si, &pi)) {
        fprintf(stderr, "android-clang-wrapper: CreateProcess failed: %lu\n", GetLastError());
        return 1;
    }
    WaitForSingleObject(pi.hProcess, INFINITE);
    DWORD code = 0;
    GetExitCodeProcess(pi.hProcess, &code);
    CloseHandle(pi.hProcess);
    CloseHandle(pi.hThread);
    return (int)code;
}
