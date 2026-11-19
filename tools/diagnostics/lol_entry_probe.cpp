#define WIN32_LEAN_AND_MEAN
#define NOMINMAX
#include <windows.h>
#include <evntrace.h>
#include <evntcons.h>
#include <tlhelp32.h>

#include <algorithm>
#include <cstddef>
#include <cstdint>
#include <cstdio>
#include <cstdlib>
#include <cstring>
#include <iterator>
#include <mutex>
#include <string>
#include <system_error>
#include <thread>

namespace {

using Ticks = unsigned long long; // Windows FILETIME，以 100 奈秒為單位。
constexpr wchar_t session_name[] = L"OxideIme-LoL-EntryProbe";
constexpr GUID session_guid = {0xb1dc1a3b, 0x3259, 0x4240, {0xb6, 0xa6, 0x07, 0x3e, 0xda, 0x60, 0x36, 0x8b}};
constexpr GUID image_provider = {0x2cb15d1d, 0x5fc1, 0x11d2, {0xab, 0xe1, 0x00, 0xa0, 0xc9, 0x11, 0xf5, 0x18}};
constexpr GUID fault_provider = {0x3d6fa8d3, 0xfe05, 0x11d0, {0x9d, 0xda, 0x00, 0xc0, 0x4f, 0xd7, 0xba, 0x7c}};
constexpr DWORD sample_ms = 15;

class Handle {
public:
    explicit Handle(HANDLE value = nullptr) : value_(value) {}
    ~Handle() { reset(); }
    Handle(const Handle&) = delete;
    Handle& operator=(const Handle&) = delete;
    void reset(HANDLE value = nullptr) {
        if (valid()) CloseHandle(value_);
        value_ = value;
    }
    bool valid() const { return value_ && value_ != INVALID_HANDLE_VALUE; }
    HANDLE get() const { return value_; }

private:
    HANDLE value_;
};

Ticks current_time() {
    FILETIME time{};
    GetSystemTimePreciseAsFileTime(&time);
    return (static_cast<Ticks>(time.dwHighDateTime) << 32) | time.dwLowDateTime;
}

struct Image {
    std::wstring dos_path;
    std::wstring nt_path;
    DWORD entry = 0;
};

bool read_image(const wchar_t* path, Image& image) {
    const Handle file(CreateFileW(path, GENERIC_READ, FILE_SHARE_READ | FILE_SHARE_WRITE | FILE_SHARE_DELETE,
                                  nullptr, OPEN_EXISTING, FILE_ATTRIBUTE_NORMAL, nullptr));
    if (!file.valid()) return false;
    DWORD count = 0;
    IMAGE_DOS_HEADER dos{};
    if (!ReadFile(file.get(), &dos, sizeof(dos), &count, nullptr) || count != sizeof(dos)
        || dos.e_magic != IMAGE_DOS_SIGNATURE || dos.e_lfanew < static_cast<LONG>(sizeof(dos))) return false;
    LARGE_INTEGER offset{};
    offset.QuadPart = dos.e_lfanew;
    IMAGE_NT_HEADERS64 pe{};
    if (!SetFilePointerEx(file.get(), offset, nullptr, FILE_BEGIN)
        || !ReadFile(file.get(), &pe, sizeof(pe), &count, nullptr) || count != sizeof(pe)
        || pe.Signature != IMAGE_NT_SIGNATURE || pe.FileHeader.Machine != IMAGE_FILE_MACHINE_AMD64
        || (pe.FileHeader.Characteristics & IMAGE_FILE_DLL) == 0
        || pe.OptionalHeader.Magic != IMAGE_NT_OPTIONAL_HDR64_MAGIC
        || pe.OptionalHeader.AddressOfEntryPoint == 0
        || pe.OptionalHeader.AddressOfEntryPoint >= pe.OptionalHeader.SizeOfImage) return false;

    wchar_t resolved[MAX_PATH]{};
    DWORD length = GetFinalPathNameByHandleW(file.get(), resolved, MAX_PATH, VOLUME_NAME_NT);
    if (!length || length >= MAX_PATH) return false;
    image.nt_path.assign(resolved, length);
    length = GetFinalPathNameByHandleW(file.get(), resolved, MAX_PATH, VOLUME_NAME_DOS);
    if (length <= 4 || length >= MAX_PATH || wcsncmp(resolved, L"\\\\?\\", 4) != 0) return false;
    image.dos_path.assign(resolved + 4, length - 4);
    image.entry = pe.OptionalHeader.AddressOfEntryPoint;
    return true;
}

bool registered_image(Image& image) {
    constexpr wchar_t key[] = L"SOFTWARE\\Classes\\CLSID\\{4BD0700E-5DD1-4310-A9D2-F3D579D54730}\\InprocServer32";
    wchar_t path[MAX_PATH]{};
    DWORD bytes = sizeof(path);
    return RegGetValueW(HKEY_LOCAL_MACHINE, key, nullptr, RRF_RT_REG_SZ | RRF_SUBKEY_WOW6464KEY,
                        nullptr, path, &bytes) == ERROR_SUCCESS
        && read_image(path, image);
}

bool is_target(DWORD pid, const wchar_t* executable) {
    DWORD own_session = 0, target_session = 0;
    if (!ProcessIdToSessionId(GetCurrentProcessId(), &own_session)
        || !ProcessIdToSessionId(pid, &target_session) || own_session != target_session) return false;
    const Handle snapshot(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0));
    if (!snapshot.valid()) return false;
    PROCESSENTRY32W process{};
    process.dwSize = sizeof(process);
    for (BOOL found = Process32FirstW(snapshot.get(), &process); found;
         found = Process32NextW(snapshot.get(), &process)) {
        if (process.th32ProcessID == pid) return _wcsicmp(process.szExeFile, executable) == 0;
    }
    return false;
}

struct Page {
    DWORD state = 0;
    DWORD protect = 0;
    DWORD type = 0;
    DWORD error = 0;
    bool same_allocation = false;
    bool operator==(const Page&) const = default;
};

struct Samples {
    Page page{};
    Ticks first = 0;
    Ticks last = 0;
    Ticks max_gap = 0;
    unsigned count = 0;
};

struct Probe {
    const Image& image;
    const wchar_t* executable;
    HANDLE finished;
    std::mutex mutex;
    Handle process;
    std::uint64_t base = 0;
    Ticks loaded = 0;
    DWORD pid = 0;
    unsigned attempt = 0;
    Samples samples{};

    Probe(const Image& dll, const wchar_t* name, HANDLE finished_event)
        : image(dll), executable(name), finished(finished_event) {}

    void flush() {
        if (!samples.count) return;
        const auto& data = samples.page;
        std::printf("{\"kind\":\"page\",\"attempt\":%u,\"first_filetime\":\"%llu\",\"last_filetime\":\"%llu\","
                    "\"max_gap_100ns\":%llu,\"count\":%u,\"state\":%lu,\"protect\":%lu,\"type\":%lu,"
                    "\"same_allocation\":%s,\"query_error\":%lu}\n",
                    attempt, samples.first, samples.last, samples.max_gap, samples.count,
                    data.state, data.protect, data.type, data.same_allocation ? "true" : "false", data.error);
        samples = {};
    }

    void sample() {
        if (!process.valid()) return;
        MEMORY_BASIC_INFORMATION info{};
        const auto* entry = reinterpret_cast<const void*>(base + image.entry);
        Page page;
        if (VirtualQueryEx(process.get(), entry, &info, sizeof(info)) == sizeof(info)) {
            page = {info.State, info.Protect, info.Type, 0,
                    reinterpret_cast<std::uint64_t>(info.AllocationBase) == base};
        } else {
            page.error = GetLastError();
        }
        const auto now = current_time();
        if (!samples.count || samples.page != page || now < samples.last) {
            flush();
            samples = {page, now, now, 0, 1};
        } else {
            samples.max_gap = std::max(samples.max_gap, now - samples.last);
            samples.last = now;
            ++samples.count;
        }
    }

    void load(DWORD loaded_pid, DWORD tid, std::uint64_t address, Ticks time) {
        if (pid) return;
        loaded = time;
        pid = loaded_pid;
        base = address;
        ++attempt;
        // 只向 Windows 查詢登錄 DLL 入口的一頁中繼資料。
        process.reset(OpenProcess(PROCESS_QUERY_INFORMATION, FALSE, pid));
        const DWORD error = process.valid() ? ERROR_SUCCESS : GetLastError();
        std::printf("{\"kind\":\"load\",\"attempt\":%u,\"pid\":%lu,\"tid\":%lu,\"filetime\":\"%llu\","
                    "\"observed_filetime\":\"%llu\",\"query_open_error\":%lu}\n",
                    attempt, pid, tid, time, current_time(), error);
        sample();
    }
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
    const auto& header = record->EventHeader;
    if (!record->UserData || (header.Flags & EVENT_HEADER_FLAG_64_BIT_HEADER) == 0) return;
    auto& probe = *static_cast<Probe*>(record->UserContext);
    const auto opcode = header.EventDescriptor.Opcode;
    const auto version = header.EventDescriptor.Version;
    const auto time = static_cast<Ticks>(header.TimeStamp.QuadPart);
    if (header.ProviderId == image_provider && (version == 2 || version == 3)) {
        // Image_Load v2、v3 的 64 位元檔名之前有三個指標欄位及八個 DWORD。
        constexpr std::size_t path_offset = 3 * sizeof(std::uint64_t) + 8 * sizeof(DWORD);
        if (record->UserDataLength < path_offset || (opcode != 10 && opcode != 2)) return;
        const auto pid = read_at<DWORD>(*record, 2 * sizeof(std::uint64_t));
        const auto base = read_at<std::uint64_t>(*record, 0);
        if (opcode == 10) {
            if ((same_path(*record, path_offset, probe.image.nt_path)
                 || same_path(*record, path_offset, probe.image.dos_path)) && is_target(pid, probe.executable)) {
                std::lock_guard lock(probe.mutex);
                probe.load(pid, header.ThreadId, base, time);
            }
        } else {
            std::lock_guard lock(probe.mutex);
            if (probe.pid && probe.pid == pid && probe.base == base && time >= probe.loaded) {
                probe.flush();
                std::printf("{\"kind\":\"unload\",\"attempt\":%u,\"filetime\":\"%llu\"}\n", probe.attempt, time);
                probe.process.reset();
                probe.pid = 0;
            }
        }
    } else if (header.ProviderId == fault_provider && opcode == 15
               && record->UserDataLength >= 2 * sizeof(std::uint64_t)) {
        std::lock_guard lock(probe.mutex);
        const auto entry = probe.base + probe.image.entry;
        if (probe.pid && probe.pid == header.ProcessId && time >= probe.loaded
            && read_at<std::uint64_t>(*record, 0) == entry && read_at<std::uint64_t>(*record, 8) == entry) {
            std::printf("{\"kind\":\"fault\",\"attempt\":%u,\"tid\":%lu,\"filetime\":\"%llu\"}\n",
                        probe.attempt, header.ThreadId, time);
        }
    }
}

HANDLE cancel_event = nullptr;

BOOL WINAPI cancel_capture(DWORD code) {
    if (code != CTRL_C_EVENT && code != CTRL_BREAK_EVENT) return FALSE;
    SetEvent(cancel_event);
    return TRUE;
}

int capture(const Image& image, const wchar_t* executable, DWORD duration_ms) {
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
    const auto start = StartTraceW(&session, session_name, &p);
    if (start != ERROR_SUCCESS) {
        std::fprintf(stderr, "StartTraceW: %lu\n", start);
        return 2;
    }
    Probe probe(image, executable, finished.get());
    EVENT_TRACE_LOGFILEW stream{};
    stream.LoggerName = info.name;
    stream.ProcessTraceMode = PROCESS_TRACE_MODE_REAL_TIME | PROCESS_TRACE_MODE_EVENT_RECORD;
    stream.EventRecordCallback = on_event;
    stream.Context = &probe;
    auto token = OpenTraceW(&stream);
    if (token == INVALID_PROCESSTRACE_HANDLE) {
        const auto error = GetLastError();
        ControlTraceW(session, nullptr, &p, EVENT_TRACE_CONTROL_STOP);
        std::fprintf(stderr, "OpenTraceW: %lu\n", error);
        return 2;
    }

    ULONG processed = ERROR_SUCCESS;
    ULONG stopped = ERROR_SUCCESS;
    DWORD wait_error = ERROR_SUCCESS;
    cancel_event = finished.get();
    const BOOL handler_set = SetConsoleCtrlHandler(cancel_capture, TRUE);
    try {
        std::printf("{\"kind\":\"ready\",\"format\":1,\"entry_rva\":%lu,\"sample_ms\":%lu}\n", image.entry, sample_ms);
        std::fflush(stdout);
        std::thread reader([&] {
            processed = ProcessTrace(&token, 1, nullptr, nullptr);
            SetEvent(probe.finished);
        });
        const auto expires = GetTickCount64() + duration_ms;
        while (GetTickCount64() < expires) {
            const auto waited = WaitForSingleObject(finished.get(), sample_ms);
            if (waited != WAIT_TIMEOUT) {
                if (waited == WAIT_FAILED) wait_error = GetLastError();
                break;
            }
            std::lock_guard lock(probe.mutex);
            probe.sample();
        }
        // 先停止追蹤工作階段，讓消費者讀完最後一批緩衝區。
        stopped = ControlTraceW(session, nullptr, &p, EVENT_TRACE_CONTROL_STOP);
        if (stopped != ERROR_SUCCESS) CloseTrace(token);
        reader.join();
        if (stopped == ERROR_SUCCESS) CloseTrace(token);
    } catch (const std::system_error&) {
        CloseTrace(token);
        ControlTraceW(session, nullptr, &p, EVENT_TRACE_CONTROL_STOP);
        if (handler_set) SetConsoleCtrlHandler(cancel_capture, FALSE);
        return 2;
    }
    if (handler_set) SetConsoleCtrlHandler(cancel_capture, FALSE);
    probe.flush();
    std::printf("{\"kind\":\"done\",\"attempts\":%u,\"trace_error\":%lu,\"stop_error\":%lu,"
                "\"wait_error\":%lu,\"events_lost\":%lu,\"buffers_lost\":%lu}\n",
                probe.attempt, processed, stopped, wait_error, p.EventsLost, p.RealTimeBuffersLost);
    return processed == ERROR_SUCCESS && stopped == ERROR_SUCCESS && !wait_error
        && !p.EventsLost && !p.RealTimeBuffersLost ? 0 : 2;
}

} // namespace

int wmain(int argc, wchar_t* argv[]) {
    wchar_t* end = nullptr;
    const auto seconds = argc == 2 ? wcstoul(argv[1], &end, 10) : 90;
    if (argc > 2 || (end && *end) || seconds < 5 || seconds > 120) {
        std::fprintf(stderr, "OxideIme-LoL-EntryProbe.exe [5-120]\n");
        return 1;
    }
    Image image;
    if (!registered_image(image)) {
        std::fprintf(stderr, "Oxide IME: cannot open the registered x64 DLL.\n");
        return 1;
    }
    return capture(image, L"League of Legends.exe", seconds * 1000);
}
