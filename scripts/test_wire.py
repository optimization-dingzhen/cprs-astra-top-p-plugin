"""Run the packaged executable over CPRS protocol 7 with a local synthetic host."""
import hashlib
import json
from pathlib import Path
import struct
import subprocess
import sys
import tarfile
import tempfile
import threading

def encode(value):
    return json.dumps(value, separators=(',', ':')).encode()

def batch(kind, p):
    response = {"model": "gpt-6.3-astra"}
    if p is not None:
        response["top_p"] = p
    data = {"type": kind, "response": response}
    meta = encode({"wire":{"protocol":"openai","payload":{"kind":"json","event":kind,"data":data}}})
    event = b'GPE2' + struct.pack('>III',len(meta),0,0) + meta
    return b'HME1' + struct.pack('>II',1,len(event)) + event

def test(proc, manifest, digest):
    def send(meta, data=None, payload=b''):
        value = b'' if data is None else encode(data)
        if value:
            meta["data_bytes"] = len(value)
        raw=encode(meta)
        proc.stdin.write(struct.pack('>IQ',len(raw),len(value)+len(payload))+raw+value+payload)
        proc.stdin.flush()

    def receive():
        header = proc.stdout.read(12)
        assert len(header)==12, "plugin closed connection"
        m,n=struct.unpack('>IQ',header)
        meta=json.loads(proc.stdout.read(m))
        k=meta.get('data_bytes',0)
        data=json.loads(proc.stdout.read(k)) if k else None
        return meta,data,proc.stdout.read(n-k)

    ids=dict(instance_id="test-instance", generation=1, incarnation="offline")
    send({"type":"hello","handshake":dict(ids, protocol_version=7, artifact_sha256=digest,
          plugin_id="local.astra-top-p", contributes=manifest["contributes"])},{})
    assert receive()[0]["type"]=="ready"
    state=None
    account=dict(account_id="test-a",provider_id="openai",credential_revision=1,name="demo",email=None,
                 upstream_user_id=None,upstream_account_id=None,plan_type="plus",authentication_kind="oauth",
                 enabled=True,credential_state="ready",has_refresh_token=False,access_token_expires_at_ms=None,
                 next_refresh_at_ms=None)
    for cid,(p,expected) in enumerate([(1.0,"normal"),(0.98,"suspect"),(None,"missing"),(0.92,"other")],1):
        call_id=2*cid-1
        call=dict(ids,call_id=call_id,stage="management",timeout_ms=95000,resource_stream=False,resource_scope_id="local")
        send({"type":"call","method":"management.handle","id":call_id,"context":call},
             dict(method="POST",path="api/check",query="",content_type="application/json",headers=[]),
             encode(dict(id="test-a",model="gpt-6.3-astra")))
        streams=reads=0
        while True:
            m,q,body=receive()
            if m["type"] in ("suspend","callback_consumed"):
                continue
            if m["type"]=="resume":
                send(dict(m,type="resumed"))
                continue
            if m["type"]=="result":
                record=json.loads(body)
                assert q["status"]==200 and record["saved"],record
                assert record["record"]["status"]==expected and record["record"]["topP"]==p,record
                assert streams==1 and reads==2 and len(state["value"]["records"])==cid
                print(expected,"passed")
                break
            assert m["type"]=="callback",m
            method=m["method"]
            r={}
            payload=b''
            if method=="host.auth.list":
                payload=encode(dict(accounts=[account],next_cursor=None))
            elif method=="host.data.quota.details":
                payload=encode(dict(schema_version=1,account_id="test-a",observed_at_ms=None,limit_reached=False,windows=[],credits=None))
            elif method in ("host.groups.ensure","host.keys.ensure"):
                payload=encode(dict(id="demo",name="test",enabled=True))
            elif method=="host.groups.change_members":
                assert json.loads(body)["add"]==["test-a"]
                payload=encode(dict(added=1,removed=0))
            elif method=="host.model.execute_stream":
                assert q["account_id"]=="test-a" and "top_p" not in json.loads(body)
                r=dict(request_id="demo",stream="stream1")
                streams+=1
            elif method=="host.model.stream_read":
                reads+=1
                r=dict(events=1,end=reads==2)
                payload=batch("response.created" if reads==1 else "response.completed",p)
            elif method=="host.state.get":
                r=dict(record=state)
            elif method=="host.state.put":
                assert q["expected_version"]==(state["version"] if state else None)
                state=dict(value=q["value"],schema_version=1,version=cid)
                r=dict(version=cid)
            else:
                raise AssertionError(method)
            send({"type":"result","id":m["id"]},r,payload)
    send(dict(type="shutdown"))
    assert proc.wait(timeout=5)==0

if __name__=="__main__":
    package=Path(sys.argv[1])
    with tempfile.TemporaryDirectory() as d, tarfile.open(package) as archive:
        manifest=json.load(archive.extractfile("plugin.json"))
        program=Path(d)/"plugin.exe"
        program.write_bytes(archive.extractfile("bin/plugin.exe").read())
        assert hashlib.sha256(program.read_bytes()).hexdigest()==manifest["package"]["files"]["bin/plugin.exe"]
        proc=subprocess.Popen([str(program)],stdin=subprocess.PIPE,stdout=subprocess.PIPE)
        timer=threading.Timer(15,proc.kill)
        timer.start()
        try:
            test(proc,manifest,hashlib.sha256(package.read_bytes()).hexdigest())
        finally:
            timer.cancel()
            if proc.poll() is None:
                proc.kill()
            proc.wait()
