#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <evntrace.h>
#include <evntcons.h>
#include <msctf.h>
#include <tlhelp32.h>

#include <array>
#include <climits>
#include <cstddef>
#include <cstdint>
#include <cstdlib>
#include <cstring>
#include <iterator>
#include <string>
#include <system_error>
#include <thread>

namespace {

constexpr wchar_t session_name[] = L"OxideIme-LoL-Recovery";
constexpr GUID session_guid = {0x2d72b6be, 0x3b93, 0x4b4f, {0x90, 0x8a, 0x39, 0x49, 0x32, 0xc9, 0x97, 0xa4}};
constexpr wchar_t server_key[] =
    L"SOFTWARE\\Classes\\CLSID\\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}\\InprocServer32";
constexpr GUID oxide_clsid = {0x4bd0700e, 0x5dd1, 0x4310, {0xa9, 0xd2, 0xf3, 0xd5, 0x79, 0xd5, 0x47, 0x30}};
constexpr GUID oxide_profile = {0x21a75529, 0x20a1, 0x4cf2, {0xb7, 0xd8, 0x1b, 0xb9, 0x42, 0x67, 0xe1, 0xc9}};
constexpr GUID image_provider = {0x2cb15d1d, 0x5fc1, 0x11d2, {0xab, 0xe1, 0x00, 0xa0, 0xc9, 0x11, 0xf5, 0x18}};
constexpr GUID fault_provider = {0x3d6fa8d3, 0xfe05, 0x11d0, {0x9d, 0xda, 0x00, 0xc0, 0x4f, 0xd7, 0xba, 0x7c}};
constexpr unsigned load_image = 10;
constexpr unsigned unload_image = 2;
constexpr unsigned access_violation = 15;
constexpr std::int64_t max_fault_to_unload = 2 * 10'000'000; // ETW 的時間單位是 100 奈秒。
constexpr int matched_pid_offset = 8; // 保留小型結束碼給狀態或錯誤。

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

struct Image {
    std::wstring dos_path;
    std::wstring nt_path;
    DWORD entry = 0;
};

bool read_image(const wchar_t* path, Image& image) {
    const Handle file(CreateFileW(path, GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                                  nullptr, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr));
    if (!file.valid()) return false;
    IMAGE_DOS_HEADER dos{};
    DWORD read = 0;
    if (!ReadFile(file.get(), &dos, sizeof(dos), &read, nullptr) || read != sizeof(dos)
        || dos.e_magic != IMAGE_DOS_SIGNATURE || dos.e_lfanew < static_cast<LONG>(sizeof(dos))) return false;
    LARGE_INTEGER offset{};
    offset.QuadPart = dos.e_lfanew;
    IMAGE_NT_HEADERS64 pe{};
    if (!SetFilePointerEx(file.get(), offset, nullptr, FILE_BEGIN)
        || !ReadFile(file.get(), &pe, sizeof(pe), &read, nullptr) || read != sizeof(pe)
        || pe.Signature != IMAGE_NT_SIGNATURE || pe.FileHeader.Machine != IMAGE_FILE_MACHINE_AMD64
        || (pe.FileHeader.Characteristics & IMAGE_FILE_DLL) == 0
        || pe.OptionalHeader.Magic != IMAGE_NT_OPTIONAL_HDR64_MAGIC
        || !pe.OptionalHeader.AddressOfEntryPoint
        || pe.OptionalHeader.AddressOfEntryPoint >= pe.OptionalHeader.SizeOfImage) return false;

    wchar_t resolved[MAX_PATH]{};
    DWORD length = GetFinalPathNameByHandleW(file.get(), resolved, MAX_PATH, VOLUME_NAME_NT);
    if (!length || length >= MAX_PATH) return false;
    image.nt_path.assign(resolved, length);
    length = GetFinalPathNameByHandleW(file.get(), resolved, MAX_PATH, VOLUME_NAME_DOS);
    if (!length || length >= MAX_PATH || wcsncmp(resolved, L"\\\\?\\", 4) != 0) return false;
    image.dos_path.assign(resolved + 4, length - 4);
    image.entry = pe.OptionalHeader.AddressOfEntryPoint;
    return true;
}

bool registered_image(Image& image) {
    wchar_t registered[MAX_PATH]{};
    DWORD bytes = sizeof(registered);
    return RegGetValueW(HKEY_LOCAL_MACHINE, server_key, nullptr, RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY,
                        nullptr, registered, &bytes) == ERROR_SUCCESS
        && read_image(registered, image);
}

bool is_game(DWORD pid) {
    DWORD session = 0, game_session = 0;
    if (!ProcessIdToSessionId(GetCurrentProcessId(), &session)
        || !ProcessIdToSessionId(pid, &game_session) || session != game_session) return false;
    const Handle snapshot(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0));
    if (!snapshot.valid()) return false;
    PROCESSENTRY32W process{};
    process.dwSize = sizeof(process);
    for (BOOL more = Process32FirstW(snapshot.get(), &process); more;
         more = Process32NextW(snapshot.get(), &process)) {
        if (process.th32ProcessID == pid) return _wcsicmp(process.szExeFile, L"League of Legends.exe") == 0;
    }
    return false;
}

bool game_in_foreground(DWORD pid) {
    DWORD foreground = 0;
    GetWindowThreadProcessId(GetForegroundWindow(), &foreground);
    return foreground == pid && is_game(pid);
}

bool oxide_is_active() {
    if (FAILED(CoInitializeEx(nullptr, COINIT_APARTMENTTHREADED))) return false;
    ITfInputProcessorProfileMgr* profiles = nullptr;
    TF_INPUTPROCESSORPROFILE active{};
    bool selected = false;
    if (SUCCEEDED(CoCreateInstance(CLSID_TF_InputProcessorProfiles, nullptr, CLSCTX_INPROC_SERVER,
                                   IID_PPV_ARGS(&profiles)))) {
        selected = profiles->GetActiveProfile(GUID_TFCAT_TIP_KEYBOARD, &active) == S_OK
            && active.clsid == oxide_clsid && active.guidProfile == oxide_profile;
        profiles->Release();
    }
    CoUninitialize();
    return selected;
}

struct Attempt {
    DWORD pid = 0;
    std::uint64_t base = 0;
    std::uint64_t entry = 0;
    std::int64_t loaded_at = 0;
    std::int64_t fault_at = 0;
};

class FailureDetector {
public:
    void load(DWORD pid, std::uint64_t base, DWORD entry, std::int64_t time) {
        for (auto& attempt : attempts_) {
            if (attempt.pid == pid && attempt.base == base) {
                attempt = {pid, base, base + entry, time, 0};
                return;
            }
        }
        attempts_[next_] = {pid, base, base + entry, time, 0};
        next_ = (next_ + 1) % attempts_.size();
    }

    void fault(DWORD pid, std::uint64_t address, std::uint64_t pc, std::int64_t time) {
        if (address != pc) return;
        for (auto& attempt : attempts_) {
            if (attempt.pid == pid && attempt.entry == pc && time >= attempt.loaded_at) attempt.fault_at = time;
        }
    }

    bool unload(DWORD pid, std::uint64_t base, std::int64_t time) {
        for (auto& attempt : attempts_) {
            if (attempt.pid != pid || attempt.base != base) continue;
            const auto matched = attempt.fault_at && time >= attempt.fault_at
                && time - attempt.fault_at <= max_fault_to_unload;
            attempt = {};
            return matched;
        }
        return false;
    }

private:
    std::array<Attempt, 8> attempts_{};
    std::size_t next_ = 0;
};

struct TraceContext {
    const Image& image;
    HANDLE finished;
    FailureDetector detector{};
    DWORD matched_pid = 0;
};

template<typename T>
T read_at(const EVENT_RECORD& event, std::size_t offset) {
    T value{};
    std::memcpy(&value, static_cast<const std::byte*>(event.UserData) + offset, sizeof(value));
    return value;
}

bool same_path(const EVENT_RECORD& event, std::size_t offset, const std::wstring& path) {
    const auto bytes = path.size() * sizeof(wchar_t);
    if (event.UserDataLength < offset + bytes + sizeof(wchar_t)
        || read_at<wchar_t>(event, offset + bytes) != L'\0') return false;
    wchar_t name[MAX_PATH];
    std::memcpy(name, static_cast<const std::byte*>(event.UserData) + offset, bytes);
    return CompareStringOrdinal(name, static_cast<int>(path.size()), path.c_str(),
                                static_cast<int>(path.size()), TRUE) == CSTR_EQUAL;
}

void WINAPI on_event(PEVENT_RECORD record) {
    auto& context = *static_cast<TraceContext*>(record->UserContext);
    const auto& header = record->EventHeader;
    if (context.matched_pid || !record->UserData || (header.Flags & EVENT_HEADER_FLAG_64_BIT_HEADER) == 0) return;
    const auto opcode = header.EventDescriptor.Opcode;
    const auto version = header.EventDescriptor.Version;
    const auto time = header.TimeStamp.QuadPart;
    if (header.ProviderId == image_provider && (version == 2 || version == 3)) {
        // Image_Load v2、v3 的 64 位元檔名之前有三個指標欄位及八個 DWORD。
        constexpr std::size_t path_offset = 3 * sizeof(std::uint64_t) + 8 * sizeof(DWORD);
        if (record->UserDataLength < path_offset || (opcode != load_image && opcode != unload_image)) return;
        const auto pid = read_at<DWORD>(*record, 2 * sizeof(std::uint64_t));
        const auto base = read_at<std::uint64_t>(*record, 0);
        if (opcode == load_image) {
            if ((same_path(*record, path_offset, context.image.nt_path)
                 || same_path(*record, path_offset, context.image.dos_path)) && is_game(pid)) {
                context.detector.load(pid, base, context.image.entry, time);
            }
        } else if (context.detector.unload(pid, base, time) && game_in_foreground(pid)) {
            context.matched_pid = pid;
            SetEvent(context.finished);
        }
    } else if (header.ProviderId == fault_provider && opcode == access_violation
               && record->UserDataLength >= 2 * sizeof(std::uint64_t)) {
        context.detector.fault(header.ProcessId, read_at<std::uint64_t>(*record, 0),
                               read_at<std::uint64_t>(*record, sizeof(std::uint64_t)), time);
    }
}

int watch(const Image& image, DWORD duration_ms) {
    const Handle finished(CreateEventW(nullptr, TRUE, FALSE, nullptr));
    if (!finished.valid()) return 1;
    struct {
        EVENT_TRACE_PROPERTIES properties{};
        wchar_t name[std::size(session_name)]{};
    } info;
    auto& p = info.properties;
    p.Wnode.BufferSize = sizeof(info);
    p.Wnode.Flags = WNODE_FLAG_TRACED_GUID;
    p.Wnode.ClientContext = 1;
    p.Wnode.Guid = session_guid;
    p.BufferSize = 128;
    p.FlushTimer = 1;
    p.LogFileMode = EVENT_TRACE_REAL_TIME_MODE | EVENT_TRACE_SYSTEM_LOGGER_MODE;
    p.EnableFlags = EVENT_TRACE_FLAG_IMAGE_LOAD | EVENT_TRACE_FLAG_MEMORY_PAGE_FAULTS | EVENT_TRACE_FLAG_NO_SYSCONFIG;
    p.LoggerNameOffset = sizeof(EVENT_TRACE_PROPERTIES);

    CONTROLTRACE_ID session = 0;
    const auto started = StartTraceW(&session, session_name, &p);
    if (started != ERROR_SUCCESS) return started == ERROR_ALREADY_EXISTS ? 2 : 1;
    TraceContext context{image, finished.get()};
    EVENT_TRACE_LOGFILEW stream{};
    stream.LoggerName = info.name;
    stream.ProcessTraceMode = PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD;
    stream.EventRecordCallback = on_event;
    stream.Context = &context;
    auto handle = OpenTraceW(&stream);
    if (handle == INVALID_PROCESSTRACE_HANDLE) {
        ControlTraceW(session, nullptr, &p, EVENT_TRACE_CONTROL_STOP);
        return 1;
    }

    ULONG processed = ERROR_SUCCESS;
    DWORD waited = WAIT_FAILED;
    try {
        std::thread reader([&] {
            processed = ProcessTrace(&handle, 1, nullptr, nullptr);
            SetEvent(finished.get());
        });
        waited = WaitForSingleObject(finished.get(), duration_ms);
        CloseTrace(handle);
        const auto stopped = ControlTraceW(session, nullptr, &p, EVENT_TRACE_CONTROL_STOP);
        reader.join();
        if (stopped != ERROR_SUCCESS) return 1;
    } catch (const std::system_error&) {
        CloseTrace(handle);
        ControlTraceW(session, nullptr, &p, EVENT_TRACE_CONTROL_STOP);
        return 1;
    }
    if (p.EventsLost || p.RealTimeBuffersLost) return 3;
    if ((processed != ERROR_SUCCESS && processed != ERROR_CANCELLED) || waited == WAIT_FAILED) return 1;
    if (context.matched_pid > INT_MAX - matched_pid_offset) return 1;
    return context.matched_pid && waited == WAIT_OBJECT_0
        ? static_cast<int>(context.matched_pid) + matched_pid_offset : 0;
}

} // namespace

int wmain(int argc, wchar_t* argv[]) {
    if (argc == 2 && wcscmp(argv[1], L"--watch") == 0) {
        Image image;
        return registered_image(image) ? watch(image, 15 * 60'000) : 4;
    }
    if (argc == 3 && wcscmp(argv[1], L"--can-restart") == 0) {
        wchar_t* end = nullptr;
        const auto pid = wcstoul(argv[2], &end, 10);
        return pid && !*end && game_in_foreground(pid) && oxide_is_active() ? 0 : 1;
    }
    return 1;
}
