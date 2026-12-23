import json
import os
import sys

LOG = os.environ["RUSTLANGIDE_FAKE_DAP_LOG"]


def send(message):
    payload = json.dumps(message).encode()
    sys.stdout.buffer.write(f"Content-Length: {len(payload)}\r\n\r\n".encode() + payload)
    sys.stdout.buffer.flush()


def send_event(name, body, seq=900):
    send({"seq": seq, "type": "event", "event": name, "body": body})


def read_request():
    length = None
    while True:
        line = sys.stdin.buffer.readline()
        if not line:
            return None
        if line in (b"\r\n", b"\n"):
            break
        if line.lower().startswith(b"content-length:"):
            length = int(line.split(b":", 1)[1].strip())
    if length is None:
        return None
    return json.loads(sys.stdin.buffer.read(length))


while True:
    request = read_request()
    if request is None:
        sys.exit(0)
    if request.get("type") == "event":
        continue
    command = request["command"]
    arguments = request.get("arguments", {})
    with open(LOG, "a", encoding="utf-8") as stream:
        stream.write(json.dumps({"command": command, "arguments": arguments}) + "\n")

    body = {}
    if command == "initialize":
        body = {
            "supportsConfigurationDoneRequest": True,
            "supportsRestartRequest": True,
            "supportsTerminateRequest": True,
            "supportsConditionalBreakpoints": True,
            "supportsHitConditionalBreakpoints": True,
            "supportsLogPoints": True,
            "supportsEvaluateForHovers": True,
        }
    elif command == "setBreakpoints":
        points = arguments.get("breakpoints", [])
        body = {
            "breakpoints": [
                {
                    "id": index + 1,
                    "verified": point.get("line") != 999,
                    "line": point.get("line"),
                    **(
                        {"message": "no executable code at line 999"}
                        if point.get("line") == 999
                        else {}
                    ),
                }
                for index, point in enumerate(points)
            ]
        }
    elif command == "threads":
        body = {"threads": [{"id": 7, "name": "main"}, {"id": 8, "name": "worker"}]}
    elif command == "stackTrace":
        body = {
            "stackFrames": [
                {
                    "id": 101,
                    "name": "main",
                    "source": {"name": "main.rs", "path": "/tmp/project/src/main.rs"},
                    "line": 10,
                    "column": 5,
                },
                {
                    "id": 100,
                    "name": "rstx_fixture::init",
                    "source": {"name": "lib.rs", "path": "/tmp/project/src/lib.rs"},
                    "line": 3,
                    "column": 1,
                },
            ]
        }
    elif command == "scopes":
        body = {
            "scopes": [
                {"name": "Locals", "variablesReference": 1001, "expensive": False},
                {"name": "Globals", "variablesReference": 1002, "expensive": True},
            ]
        }
    elif command == "variables":
        reference = arguments.get("variablesReference")
        if reference == 1001:
            body = {
                "variables": [
                    {"name": "x", "value": "42", "type": "i32", "variablesReference": 0},
                    {
                        "name": "point",
                        "value": "Point { x: 1, y: 2 }",
                        "type": "Point",
                        "variablesReference": 5001,
                    },
                ]
            }
        elif reference == 5001:
            body = {
                "variables": [
                    {"name": "x", "value": "1", "type": "i32", "variablesReference": 0},
                    {"name": "y", "value": "2", "type": "i32", "variablesReference": 0},
                ]
            }
        else:
            body = {"variables": []}
    elif command == "evaluate":
        expression = arguments.get("expression", "")
        if "boom" in expression:
            body = {}
            send(
                {
                    "seq": 500 + request["seq"],
                    "type": "response",
                    "request_seq": request["seq"],
                    "success": False,
                    "command": command,
                    "message": "cannot evaluate expression",
                    "body": {"error": {"id": 1, "format": "cannot evaluate expression"}},
                }
            )
            continue
        body = {"result": f"{expression} = 0", "type": "i64", "variablesReference": 0}
    elif command in ("continue", "next", "stepIn", "stepOut", "pause", "restart"):
        body = {"allThreadsContinued": command == "continue", "threadId": 7}

    send(
        {
            "seq": 100 + request["seq"],
            "type": "response",
            "request_seq": request["seq"],
            "success": True,
            "command": command,
            "body": body,
        }
    )

    if command == "configurationDone":
        send_event("breakpoint", {"reason": "changed", "breakpoint": {"id": 1, "verified": True}}, 910)
        send_event("output", {"category": "stdout", "output": "fixture started\n"}, 911)
        send_event("stopped", {"reason": "breakpoint", "threadId": 7}, 912)
    elif command in ("continue", "next", "stepIn", "stepOut", "restart"):
        send_event("stopped", {"reason": "step", "threadId": 7}, 920 + request["seq"])
    elif command == "disconnect":
        sys.exit(0)
