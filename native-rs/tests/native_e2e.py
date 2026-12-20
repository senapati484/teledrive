#!/usr/bin/env python3
"""Offline black-box acceptance tests against the compiled Rust executable. No accounts or Internet."""
import contextlib, hashlib, http.client, json, os, pathlib, subprocess, sys, tempfile
from urllib.parse import urlsplit, quote
BIN=pathlib.Path(sys.argv[1]).resolve()
def cmd(*args,ok=True):
    p=subprocess.run([BIN,*map(str,args)],capture_output=True,text=True,timeout=20)
    assert (p.returncode==0)==ok,(args,p.stdout,p.stderr)
    return p.stdout
@contextlib.contextmanager
def host(root,dist):
    process=subprocess.Popen([BIN,"serve","--profile",root,"--assets",dist],stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True)
    try:
        import select
        assert select.select([process.stdout],[],[],15)[0],"Start timed out"
        line=process.stdout.readline()
        assert "http://127.0.0.1:" in line,(line,process.stderr.read() if process.poll() is not None else "")
        addr=urlsplit(line.split()[1]).netloc
        yield addr
    finally:
        process.terminate()
        try: process.wait(timeout=6)
        except subprocess.TimeoutExpired: process.kill(); process.wait()
def req(addr,path,body=None,headers=None,method=None):
    c=http.client.HTTPConnection(addr,timeout=12)
    base={"Host":addr,"Origin":"http://"+addr,"X-Re-TeleDrive":"1","Content-Type":"application/json"}
    if headers:base.update(headers)
    c.request(method or ("POST" if body is not None else "GET"),path,body,base);r=c.getresponse();data=r.read();code=r.status;h=dict((k.lower(),v) for k,v in r.getheaders());c.close();return code,h,data
def api(addr,action,**fields):
    st,_,v=req(addr,"/api",json.dumps(dict(action=action,**fields)).encode())
    assert st==200,(action,st,v)
    return json.loads(v)
with tempfile.TemporaryDirectory() as tmp:
    tmp=pathlib.Path(tmp);profile=tmp/"profile";assets=tmp/"dist";assets.mkdir()
    (assets/"index.html").write_text('<!doctype html><title>offline test</title>')
    cmd("init",profile);cmd("init",profile,ok=False)
    chunk={"teledrive_index":True,"version":3,"chunkIndex":0,"totalChunks":1,"files":[]}
    msg=tmp/"997.txt";msg.write_text(json.dumps(chunk))
    assert json.loads(cmd("inspect",msg))["files"]==0
    cmd("import",tmp/"imported",msg)
    chunk["totalChunks"]=2;msg.write_text(json.dumps(chunk));cmd("import",tmp/"partial",msg,ok=False);assert not (tmp/"partial").exists()
    with host(profile,assets) as addr:
        r,headers,_=req(addr,"/");assert r==200 and headers["x-frame-options"]=="DENY" and "nosniff" in headers["x-content-type-options"]
        assert req(addr,"/.env")[0]==404
        assert req(addr,"/api",b'{"action":"state"}',{"Origin":"https://untrusted.invalid"})[0]==403
        assert req(addr,"/api",b'{"action":"state"}',{"Host":"untrusted.invalid"})[0]==403
        assert req(addr,"/api",b'{"action":"state"}',{"X-Re-TeleDrive":"no"})[0]==403
        assert api(addr,"state")["mode"]=="local"
        api(addr,"create_folder",name="Pictures",folderId=None)
        folders=api(addr,"list",scope="drive",folderId=None)["items"];assert len(folders)==1 and folders[0]["kind"]=="folder";fld=folders[0]["id"]
        content=("Hello — Привет!\n"*60000).encode()
        code,_,v=req(addr,"/upload?folderId="+quote(fld),content,{"X-File-Name":quote("Привет.txt"),"Content-Type":"application/octet-stream"})
        assert code==200,(code,v);item=json.loads(v)["id"]
        assert req(addr,"/upload?folderId="+quote(fld),b"other",{"X-File-Name":quote("Привет.txt")})[0]==409
        api(addr,"star",id=item,starred=True); assert api(addr,"list",scope="starred")["items"][0]["name"]=="Привет.txt"
        api(addr,"rename",id=item,name="hello.txt");api(addr,"move",id=item,folderId=None)
        result=api(addr,"preview",id=item);assert result["truncated"] and result["text"].startswith("Hello")
        url=api(addr,"download_url",id=item)["url"]
        code,h,data=req(addr,url);assert code==200 and hashlib.sha256(content).digest()==hashlib.sha256(data).digest() and h["content-disposition"].startswith("attachment")
        assert req(addr,url)[0]==404
        raw=bytes(range(128))
        st,_,body=req(addr,"/upload",raw,{"X-File-Name":"clip.mp4","Content-Type":"application/octet-stream"})
        assert st==200,(st,body); media_id=json.loads(body)["id"]
        preview=api(addr,"preview",id=media_id);assert preview["kind"]=="video" and preview["url"].startswith("/media/")
        st,h,b=req(addr,preview["url"],headers={"Range":"bytes=17-46"});assert st==206 and b==raw[17:47] and h["content-range"]=="bytes 17-46/128"
        assert req(addr,preview["url"],headers={"Range":"bytes=-4"})[2]==raw[-4:]
        assert req(addr,preview["url"],headers={"Range":"bytes=130-"})[0]==416
        assert req(addr,preview["url"],headers={"Sec-Fetch-Site":"cross-site"})[0]==403
        st,_,b=req(addr,"/upload",b"food,cost\npea,7\n",{"X-File-Name":"food.csv"}); assert st==200
        model=api(addr,"preview",id=json.loads(b)["id"]); assert model["kind"]=="spreadsheet" and ["pea","7"] in model["sheets"][0]["rows"]
        api(addr,"archive",id=item,archived=True);assert api(addr,"list",scope="archived")["items"][0]["id"]==item
        assert not api(addr,"list",scope="search",query="hello")["items"]
        api(addr,"archive",id=item,archived=False)
        assert api(addr,"list",scope="drive",category="videos",sort="sizeDesc")["items"][0]["id"]==media_id
        st,_,_=req(addr,"/api",json.dumps(dict(action="trash",ids=[item,"stale-id"])).encode())
        assert st==422 and not api(addr,"list",scope="trash")["items"]
        api(addr,"trash",ids=[item]);assert api(addr,"list",scope="trash")["items"][0]["id"]==item
        api(addr,"restore",id=item);assert not api(addr,"list",scope="starred")["items"]  # upstream Archive clears stars
        api(addr,"star",id=item,starred=True);api(addr,"set_setting",key="theme",value="dark")
        assert api(addr,"list",scope="search",query="hello")["items"][0]["id"]==item
    exported=tmp/"offline-export";stage=tmp/"export-stage"
    cmd("export-local","--profile",profile,"--id",item,"--output",exported,"--stage",stage)
    assert exported.read_bytes()==content
    cmd("export-local","--profile",profile,"--id",item,"--output",exported,"--stage",stage,ok=False)
    with host(profile,assets) as addr:
        assert api(addr,"state")["theme"]=="dark" and api(addr,"list",scope="starred")["items"][0]["id"]==item
        api(addr,"trash",id=item);api(addr,"delete",id=item);assert not api(addr,"list",scope="trash")["items"]
    csv=tmp/"people.csv";csv.write_text("name,age\nAda,21\n");assert "Ada" in cmd("preview",csv)
    html=tmp/"tiny.html";html.write_text("<p>Safe</p><script>throw 5</script>")
    inert=json.loads(cmd("preview",html))["html"];assert "<p>Safe</p>" in inert and "<script" not in inert
print("PASS: CLI, profile no-clobber, strict import, HTTP security, folder/file lifecycle, streaming byte identity, search, preview and restart.")
