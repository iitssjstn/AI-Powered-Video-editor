"""Copies the features of a part of Mr. HiSum: visual as 8-bit (as they were published), sound as float16."""
import h5py,json,numpy as np,csv,sys,os,time
from multiprocessing import Pool
from remote import Remote
base="https://huggingface.co/datasets/hminjeong/TripleSumm-Mr.HiSum/resolve/main/"
H=None
def init():
    global H
    time.sleep(np.random.default_rng(os.getpid()).random()*8)
    H=[h5py.File(Remote(base+f,block=2**18),"r") for f in ("mrhisum_feat_visual_inceptionv3.h5","mrhisum_feat_audio_ast.h5")]
def one(k):
    try:
        v,a=H[0][k][:],H[1][k][:]
        if v.shape[0]!=a.shape[0]: return k,None,None
        return k,np.clip((v+2)*63.75+.5,0,255).astype(np.uint8),a.astype(np.float16)
    except Exception as e: return k,None,str(e)[:80]
if __name__=="__main__":
    sp=json.load(open("mrhisum_split.json")); rng=np.random.default_rng(1)
    pick=lambda k,n:[str(x) for x in rng.permutation([x for x in sp[k] if x!="sNMV"])[:n]]
    parts={"train":pick("train_keys",9000),"val":pick("val_keys",800),"test":pick("test_keys",1909)}
    json.dump(parts,open("feat/parts.json","w")); order=parts["test"]+parts["val"]+parts["train"]
    idx=[];n=0;bad=0;t=time.time()
    with Pool(12,init) as p, open("feat/v.u8","wb") as fv, open("feat/a.f16","wb") as fa:
        for i,(k,v,a) in enumerate(p.imap(one,order,chunksize=4)):
            if v is None: bad+=1; print("bad",k,a,flush=True); continue
            fv.write(v.tobytes()); fa.write(a.tobytes()); idx.append((k,n,len(v))); n+=len(v)
            if i%200==0: json.dump(idx,open("feat/idx.json","w")); print(i,n,bad,round(time.time()-t),flush=True)
    json.dump(idx,open("feat/idx.json","w")); print("klaar",len(idx),n,bad,round(time.time()-t))
