"""量度隔離 Broker 新程序至首個有效回應，以及暖機後每次新連線往返時間。"""

import json
import subprocess
import sys
import tempfile
import time
from pathlib import Path

sys.path.insert(0, "tests")
from tsf_smart_test import pipe_request, report_broker_memory, sandbox, stage_fixture


def sample(pipe, group):
    if group == "字":
        request = (0x18, 14, b"hongvv")
    else:
        payload = json.dumps(
            dict(
                code="neihou",
                locked=[],
                position=None,
                include_base=False,
                include_readings=True,
            )
        ).encode()
        request = (0x88, 15, payload)
    begin = time.perf_counter_ns()
    status, count, data = pipe_request(pipe, *request)
    us = (time.perf_counter_ns() - begin) / 1000
    if status != 0 or (group == "句" and data[8:] == b"[]"):
        return None
    if group == "字":
        assert count and "行".encode() in data
    else:
        assert any(item["text"] == "你好" for item in json.loads(data[8:])), data[:120]
    return us


kernel, _, _ = sandbox.configure_api()
with tempfile.TemporaryDirectory(dir="work/rebuild") as d:
    fixture = Path(d).resolve()
    _, exe = stage_fixture(fixture, Path(sys.argv[1]), Path(sys.argv[2]), "all-assets")
    pipe = sandbox.get_pipe_name(kernel, fixture)
    for cycle in range(12):
        group = ("字", "句")[cycle % 2]
        start = time.perf_counter_ns()
        server = subprocess.Popen([exe], creationflags=subprocess.CREATE_NO_WINDOW)
        try:
            while True:
                try:
                    first = sample(pipe, group)
                    if first is not None:
                        break
                    if time.perf_counter_ns() - start > 20e9:
                        raise TimeoutError(group)
                    time.sleep(0.002)
                except OSError as exc:
                    if (
                        exc.winerror not in (2, 109, 231, 232)
                        or server.poll() is not None
                        or time.perf_counter_ns() - start > 20e9
                    ):
                        raise
                    time.sleep(0.002)
            print(
                "first",
                group,
                (time.perf_counter_ns() - start) / 1e6,
                first,
                flush=True,
            )
            for kind in ("字", "句"):
                deadline = time.perf_counter() + 20
                while sample(pipe, kind) is None:
                    if time.perf_counter() > deadline:
                        raise TimeoutError(kind)
                    time.sleep(0.002)
                print("warm", kind, *[sample(pipe, kind) for _ in range(30)])
            report_broker_memory(server)
        finally:
            server.terminate()
            server.wait(timeout=5)
