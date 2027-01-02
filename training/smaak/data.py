import json,h5py,numpy as np
S="/tmp/claude-0/s/974987365738/scratchpad/ai/"
idx={k:(o,n) for k,o,n in json.load(open(S+"feat/idx.json"))}; parts=json.load(open(S+"feat/parts.json"))
V=np.memmap(S+"feat/v.u8",np.uint8,"r"); A=np.memmap(S+"feat/a.f16",np.float16,"r"); curve=np.load(S+"curve.npy")
g=h5py.File(S+"mrhisum_gt.h5"); gt={k:g[k]["gt_score"][:].astype(np.float32) for k in idx}
def feats(k):
    o,n=idx[k]; return V[o*1024:(o+n)*1024].reshape(n,1024).astype(np.float32)/63.75-2, A[o*768:(o+n)*768].reshape(n,768).astype(np.float32)
def place(n): return np.interp(np.linspace(0,1,n),np.linspace(0,1,100),curve).astype(np.float32)
def batch(ks,T=300,am=None):
    v,a,m,y=np.zeros((len(ks),T,1024),np.float32),np.zeros((len(ks),T,768),np.float32),np.zeros((len(ks),T),np.float32),np.zeros((len(ks),T),np.float32)
    for i,k in enumerate(ks):
        x,z=feats(k); n=len(x); v[i,:n]=x; a[i,:n]=(z-am[0])/am[1]; m[i,:n]=1; t=gt[k][:n]-place(n); y[i,:n]=(t-t.mean())/(t.std()+1e-6)
    return v,a,m,y
