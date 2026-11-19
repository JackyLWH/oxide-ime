#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <msctf.h>
#include <tlhelp32.h>

#include <cstdlib>
#include <filesystem>
#include <iterator>
#include <optional>
#include <set>
#include <string>
#include <utility>

namespace {

constexpr wchar_t settings_key[] = L"Software\\RustIme";
constexpr wchar_t option_name[] = L"LolRestartOnEntry";
constexpr wchar_t watch_mutex[] = L"Local\\OxideIme-LoL-EntryWatch";
constexpr wchar_t game_image[] = L"League of Legends.exe";
constexpr ULONGLONG settle_ms = 1500;
constexpr DWORD poll_ms = 200;

class Handle {
public:
    explicit Handle(HANDLE value) : value_(value) {}
    ~Handle() { if (valid()) CloseHandle(value_); }
    Handle(const Handle&) = delete;
    Handle& operator=(const Handle&) = delete;
    HANDLE get() const { return value_; }
    bool valid() const { return value_ && value_ != INVALID_HANDLE_VALUE; }

private:
    HANDLE value_;
};

bool enabled() {
    DWORD value = 0, bytes = sizeof(value);
    return RegGetValueW(HKEY_CURRENT_USER, settings_key, option_name, RRF_RT_REG_DWORD,
                        nullptr, &value, &bytes) == ERROR_SUCCESS && value == 1;
}

bool ordinary_user() {
    HANDLE raw = nullptr;
    if (!OpenProcessToken(GetCurrentProcess(), TOKEN_QUERY, &raw)) return false;
    const Handle token(raw);
    TOKEN_ELEVATION elevation{};
    DWORD bytes = 0;
    return GetTokenInformation(token.get(), TokenElevation, &elevation, sizeof(elevation), &bytes)
        && !elevation.TokenIsElevated;
}

using GamePids = std::set<DWORD>;

std::optional<GamePids> game_processes() {
    const Handle snapshot(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0));
    if (!snapshot.valid()) return std::nullopt;
    PROCESSENTRY32W process{};
    process.dwSize = sizeof(process);
    if (!Process32FirstW(snapshot.get(), &process)) return std::nullopt;
    GamePids games;
    do {
        if (_wcsicmp(process.szExeFile, game_image) == 0) {
            games.insert(process.th32ProcessID);
        }
    } while (Process32NextW(snapshot.get(), &process));
    if (GetLastError() != ERROR_NO_MORE_FILES) return std::nullopt;
    return games;
}

DWORD foreground_pid() {
    // 前景視窗來自目前桌面，可直接比對 PID，無須向遊戲程序要求額外查詢權限。
    const auto window = GetForegroundWindow();
    DWORD pid = 0;
    if (window && IsWindowVisible(window) && !IsIconic(window)) {
        GetWindowThreadProcessId(window, &pid);
    }
    return pid;
}

bool oxide_is_active() {
    constexpr GUID clsid = {0x4bd0700e, 0x5dd1, 0x4310, {0xa9, 0xd2, 0xf3, 0xd5, 0x79, 0xd5, 0x47, 0x30}};
    constexpr GUID profile = {0x21a75529, 0x20a1, 0x4cf2, {0xb7, 0xd8, 0x1b, 0xb9, 0x42, 0x67, 0xe1, 0xc9}};
    if (FAILED(CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED))) return false;
    ITfInputProcessorProfileMgr* profiles = nullptr;
    TF_INPUTPROCESSORPROFILE active{};
    bool selected = false;
    if (SUCCEEDED(CoCreateInstance(CLSID_TF_InputProcessorProfiles, nullptr, CLSCTX_INPROC_SERVER,
                                   IID_PPV_ARGS(&profiles)))) {
        selected = profiles->GetActiveProfile(GUID_TFCAT_TIP_KEYBOARD, &active) == S_OK
            && active.clsid == clsid && active.guidProfile == profile;
        profiles->Release();
    }
    CoUninitialize();
    return selected;
}

bool can_restart(DWORD pid) {
    if (!enabled() || foreground_pid() != pid) return false;
    const auto games = game_processes();
    return games && games->contains(pid) && oxide_is_active() && foreground_pid() == pid;
}

class MatchEntry {
public:
    explicit MatchEntry(GamePids existing) : handled_(std::move(existing)) {}

    void focus(DWORD pid, const GamePids& running, ULONGLONG now) {
        std::erase_if(handled_, [&](DWORD handled) { return !running.contains(handled); });
        pending_ = running.contains(pid) && !handled_.contains(pid) ? pid : 0;
        since_ = now;
    }

    DWORD ready(ULONGLONG now) {
        if (!pending_ || now - since_ < settle_ms) return 0;
        handled_.insert(pending_);
        return std::exchange(pending_, 0);
    }

private:
    GamePids handled_;
    DWORD pending_ = 0;
    ULONGLONG since_ = 0;
};

void restart_ime(DWORD pid) {
    wchar_t image[32768]{};
    wchar_t system[MAX_PATH]{};
    const auto image_length = GetModuleFileNameW(nullptr, image, static_cast<DWORD>(std::size(image)));
    const auto system_length = GetSystemDirectoryW(system, static_cast<UINT>(std::size(system)));
    if (!image_length || image_length >= std::size(image) || !system_length || system_length >= std::size(system)) return;
    const auto root = std::filesystem::path(image).parent_path().parent_path();
    const auto script = root / LR"(scripts\maintenance.ps1)";
    const auto powershell = std::filesystem::path(system) / LR"(WindowsPowerShell\v1.0\powershell.exe)";
    auto command = L"\"" + powershell.wstring()
        + L"\" -NoProfile -STA -NonInteractive -ExecutionPolicy Bypass -File \"" + script.wstring()
        + L"\" -Action RestartForLoL -GameProcessId " + std::to_wstring(pid);
    STARTUPINFOW startup{};
    startup.cb = sizeof(startup);
    PROCESS_INFORMATION process{};
    if (CreateProcessW(powershell.c_str(), command.data(), nullptr, nullptr, FALSE, CREATE_NO_WINDOW,
                       nullptr, root.c_str(), &startup, &process)) {
        CloseHandle(process.hThread);
        CloseHandle(process.hProcess);
    }
}

int watch_entry() {
    if (!ordinary_user() || !enabled()) return 1;
    const Handle mutex(CreateMutexW(nullptr, FALSE, watch_mutex));
    if (!mutex.valid()) return 1;
    const auto wait = WaitForSingleObject(mutex.get(), 500);
    if (wait == WAIT_TIMEOUT) return 0;
    if (wait != WAIT_OBJECT_0 && wait != WAIT_ABANDONED) return 1;
    auto existing = game_processes();
    if (!existing) return 1;
    MatchEntry entry(std::move(*existing));
    DWORD previous = 0;
    while (enabled()) {
        const auto foreground = foreground_pid();
        const auto now = GetTickCount64();
        if (foreground != previous) {
            const auto games = game_processes();
            if (!games) {
                Sleep(poll_ms);
                continue;
            }
            entry.focus(foreground, *games, now);
            previous = foreground;
        }
        if (const auto pid = entry.ready(now); pid && can_restart(pid)) restart_ime(pid);
        Sleep(poll_ms);
    }
    ReleaseMutex(mutex.get());
    return 0;
}

} // namespace

int wmain(int argc, wchar_t* argv[]) {
    if (argc == 2 && wcscmp(argv[1], L"--watch-entry") == 0) return watch_entry();
    if (argc == 3 && wcscmp(argv[1], L"--can-restart") == 0) {
        wchar_t* end = nullptr;
        const auto pid = wcstoul(argv[2], &end, 10);
        return pid && !*end && can_restart(pid) ? 0 : 1;
    }
    return 1;
}
