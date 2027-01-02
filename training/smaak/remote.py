import io,requests,time
class Remote(io.RawIOBase):
    """Reads parts of a file on Hugging Face without downloading it whole."""
    def __init__(s,url,block=2**20):
        s.url=url; s.s=requests.Session(); s.pos=0; s.block=block; s.cache={}; s.real=None
        r=s.get(0,1); s.size=int(r.headers["content-range"].split("/")[1])
    def get(s,a,b):
        for i in range(8):
            try:
                r=s.s.get(s.real or s.url,headers={"Range":f"bytes={a}-{b-1}"},timeout=90)
                if r.status_code==206: s.real=r.url; return r
                s.real=None
                if r.status_code==429: time.sleep(15)
            except requests.RequestException as e: s.real=None; err=e
            time.sleep(1+i)
        raise IOError(f"{r.status_code}")
    def readable(s): return True
    def seekable(s): return True
    def seek(s,o,w=0): s.pos=o if w==0 else s.pos+o if w==1 else s.size+o; return s.pos
    def tell(s): return s.pos
    def read_at(s,a,n):
        out=b""
        while n>0:
            k=a//s.block
            if k not in s.cache:
                if len(s.cache)>400: s.cache.pop(next(iter(s.cache)))
                s.cache[k]=s.get(k*s.block,min((k+1)*s.block,s.size)).content
            c=s.cache[k][a-k*s.block:][:n]; out+=c; a+=len(c); n-=len(c)
            if not c: break
        return out
    def readinto(s,b):
        d=s.read_at(s.pos,min(len(b),s.size-s.pos)); b[:len(d)]=d; s.pos+=len(d); return len(d)
