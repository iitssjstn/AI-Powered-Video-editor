import sys,time,json,pickle,numpy as np,jax,jax.numpy as jnp,optax
from concurrent.futures import ThreadPoolExecutor
from scipy.stats import spearmanr
import model_a as model,data
import jax.numpy as _j
_f=model.forward
model.forward=lambda p,v,a,m,key=None,r=.25:_f(p,v*0,a,m,key=None if key is None else key,r=r)
from data import *
N,EP,LR,out=int(sys.argv[1]),int(sys.argv[2]),float(sys.argv[3]),sys.argv[4]
tr=[k for k in parts["train"] if k in idx][:N]; va=[k for k in parts["val"] if k in idx]; te=[k for k in parts["test"] if k in idx]
am=np.concatenate([feats(k)[1][::20] for k in tr[:600]]); am=(am.mean(0),am.std(0)+1e-3)
p=model.init(jax.random.key(0)); BS=24; steps=EP*(len(tr)//BS); print(len(tr),len(va),len(te),"gewichten",model.size(p),"stappen",steps,flush=True)
opt=optax.chain(optax.clip_by_global_norm(1.),optax.adamw(optax.warmup_cosine_decay_schedule(0,LR,min(200,steps//5),steps),weight_decay=.05)); st=opt.init(p)
def pear(s,y,m):
    n=m.sum(1,keepdims=True); c=lambda z:(z-(z*m).sum(1,keepdims=True)/n)*m; s,y=c(s),c(y)
    return (s*y).sum(1)/jnp.sqrt((s*s).sum(1)*(y*y).sum(1)+1e-4)
def loss(p,b,k): return (1-pear(model.forward(p,*b[:3],key=k),b[3],b[2])).mean()
@jax.jit
def step(p,st,b,k): l,gr=jax.value_and_grad(loss)(p,b,k); u,st=opt.update(gr,st,p); return optax.apply_updates(p,u),st,l
fwd=jax.jit(lambda p,v,a,m:model.forward(p,v,a,m))
def score(p,ks): 
    o={}
    for i in range(0,len(ks),24):
        b=batch(ks[i:i+24],am=am); s=np.asarray(fwd(p,*b[:3]))
        for j,k in enumerate(ks[i:i+24]): o[k]=s[j,:idx[k][1]]
    return o
def sp(a,b): r=spearmanr(a,b)[0]; return 0. if np.isnan(r) else r
def cap(s,y,r=.25): n=max(1,int(len(y)*r)); i=np.argsort(-s)[:n]; return (y[i].mean()-y.mean())/(np.sort(y)[::-1][:n].mean()-y.mean()+1e-9)
def report(o):
    r=dict(inhoud=np.mean([sp(o[k],gt[k]-place(len(o[k]))) for k in o]),rang=np.mean([sp(o[k],gt[k]) for k in o]),gevangen=np.mean([cap(o[k],gt[k]) for k in o]))
    z=lambda x:(x-x.mean())/(x.std()+1e-6)
    r["met plaats"]=np.mean([sp(z(o[k])+.6*z(place(len(o[k]))),gt[k]) for k in o]); return {k:round(float(v),3) for k,v in r.items()}
def mk(ks): n=max(idx[k][1] for k in ks); return batch(ks,next(t for t in (160,200,240,300) if n<=t),am)
if __name__=="__main__":
    rng=np.random.default_rng(0); key=jax.random.key(1); t=time.time(); n=0; best=-1
    with ThreadPoolExecutor(2) as ex:
        for e in range(EP):
            # Videos of about the same length together, so little time goes to padding.
            order=sorted(tr,key=lambda k:idx[k][1]+rng.normal()*12); bs=[order[i:i+BS] for i in range(0,len(order)-BS+1,BS)]; rng.shuffle(bs); fut=[]; ls=[]; it=iter(bs)
            for _ in range(4): fut.append(ex.submit(mk,next(it)))
            while fut:
                b=fut.pop(0).result(); nx=next(it,None)
                if nx is not None: fut.append(ex.submit(mk,nx))
                key,k=jax.random.split(key); p,st,l=step(p,st,b,k); ls.append(float(l)); n+=1
                if n in (5,50) or n%200==0: print(n,round(np.mean(ls[-100:]),3),round(time.time()-t),"s",flush=True)
            r=report(score(p,va[:400])); print("ronde",e+1,"fout",round(np.mean(ls),3),"val",r,round(time.time()-t),"s",flush=True)
            if r["inhoud"]>best: best=r["inhoud"]; pickle.dump((jax.tree.map(np.asarray,p),am),open(out,"wb"))
    p,am2=pickle.load(open(out,"rb")); print("TEST",report(score(p,te)),flush=True)
