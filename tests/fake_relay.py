import json, os, socket, sys, time, urllib.request
from pathlib import Path
trace = Path(os.environ["CODEXER_TEST_TRACE"])
def note(value):
    with trace.open("a", encoding="utf-8") as f: f.write(value + "\n")
def wait(value):
    end = time.monotonic() + 20
    while time.monotonic() < end:
        if trace.exists() and value in trace.read_text(): return
        time.sleep(.05)
    raise TimeoutError(value)
thread = "aaaaaaaa-aaaa-4aaa-8aaa-aaaaaaaaaaaa"
if "app-server" in sys.argv:
    note("appserver pid " + str(os.getpid()))
    base = json.loads(sys.argv[sys.argv.index("-c") + 1].split("=", 1)[1])
    login = None
    def request(label, data, request_thread=thread):
        req = urllib.request.Request(base + "/responses", data=data, method="POST", headers={
            "Authorization":"Bearer " + os.environ["OPENAI_API_KEY"],
            "thread-id":request_thread, "Content-Type":"application/json"})
        with urllib.request.build_opener(urllib.request.ProxyHandler({})).open(req, timeout=10) as r:
            note(label + " " + r.read().decode())
    for line in sys.stdin:
        msg=json.loads(line); method=msg.get("method")
        if method=="initialize": print(json.dumps({"id":msg["id"],"result":{}}),flush=True)
        elif method=="account/login/start":
            login=msg["params"]["chatgptAccountId"]
            note("login " + login)
            print(json.dumps({"id":msg["id"],"result":{}}),flush=True)
        elif method=="account/rateLimits/read":
            note("quota " + str(login))
            print(json.dumps({"id":msg["id"],"result":{"account":login}}),flush=True)
        elif method=="thread/compact/start":
            print(json.dumps({"id":msg["id"],"result":{}}),flush=True)
            print(json.dumps({"method":"turn/started","params":{"threadId":thread,"turn":{"id":"compact-turn"}}}),flush=True)
            request("compact",b'{}')
            print(json.dumps({"method":"turn/completed","params":{"threadId":thread,"turn":{"id":"compact-turn"}}}),flush=True)
        elif method=="turn/start":
            turn="turn-"+str(msg["id"])
            print(json.dumps({"id":msg["id"],"result":{"turn":{"id":turn}}}),flush=True)
            print(json.dumps({"method":"turn/started","params":{"threadId":thread,"turn":{"id":turn}}}),flush=True)
            if msg["id"]==2:
                request("first",b'{}'); wait("selection done")
                child="bbbbbbbb-bbbb-4bbb-8bbb-bbbbbbbbbbbb"
                print(json.dumps({"method":"turn/started","params":{"threadId":child,"turn":{"id":"child-turn"}}}),flush=True)
                request("child",b'{}',child)
                print(json.dumps({"method":"turn/completed","params":{"threadId":child,"turn":{"id":"child-turn"}}}),flush=True)
                request("second",b'{}')
            elif msg["id"]==3:
                request("fallback",b'{"limit":true}'); request("after-fallback",b'{}')
            elif msg["id"]==5:
                request("next-turn",b'{}')
            print(json.dumps({"method":"turn/completed","params":{"threadId":thread,"turn":{"id":turn}}}),flush=True)
else:
    from websockets.sync.client import connect
    url=sys.argv[sys.argv.index("--remote")+1]
    with connect(url, additional_headers={"Authorization":"Bearer "+os.environ["CODEXER_STATUS_RELAY_TOKEN"]},open_timeout=10) as ws:
        def send(obj): ws.send(json.dumps(obj))
        def receive(method=None, ident=None):
            while True:
                value=json.loads(ws.recv(timeout=20))
                if (method and value.get("method")==method) or (ident is not None and value.get("id")==ident): return value
        def completed(turn):
            while True:
                value=receive(method="turn/completed")
                if value.get("params",{}).get("turn",{}).get("id")==turn: return
        send({"id":1,"method":"initialize","params":{"capabilities":{}}}); receive(ident=1)
        send({"method":"initialized"})
        state_file=Path(os.environ["CODEXER_HOME"])/"state.json"
        end=time.monotonic()+15
        while time.monotonic()<end:
            state=json.loads(state_file.read_text())
            if all(p.get("login_fingerprint") for p in state["profiles"]): break
            time.sleep(.05)
        else: raise TimeoutError("profile scans")
        send({"id":2,"method":"turn/start","params":{"threadId":thread}})
        wait("first ")
        root=Path(os.environ["CODEXER_HOME"]); endpoint=json.loads((root/"endpoint.json").read_text())
        packet={"token":endpoint["token"],"request":{"Select":os.environ["CODEXER_TEST_PROFILE_B"]}}
        with socket.create_connection(("127.0.0.1",endpoint["port"]),timeout=5) as conn:
            conn.sendall(json.dumps(packet).encode()+b"\n")
            assert json.loads(conn.makefile("rb").readline()).get("result")=="ok"
        note("selection done"); completed("turn-2")
        send({"id":3,"method":"turn/start","params":{"threadId":thread}}); completed("turn-3")
        send({"id":4,"method":"account/rateLimits/read"}); result=receive(ident=4)
        note("observed-quota " + str(result.get("result",{}).get("account")))
        send({"id":5,"method":"turn/start","params":{"threadId":thread}}); completed("turn-5")
        send({"id":6,"method":"thread/compact/start","params":{"threadId":thread}}); completed("compact-turn")
        note("test done")
