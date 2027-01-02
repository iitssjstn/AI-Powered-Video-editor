"""The editor's own model: looks at picture and sound per second, and says how much each second matters."""
import jax,jax.numpy as jnp,numpy as np
D=192;B=3;H=4
def dense(k,i,o,s=1.): return {"w":jax.random.normal(k,(i,o))*s/np.sqrt(i),"b":jnp.zeros(o)}
def ap(p,x): return x@p["w"]+p["b"]
def ln(p,x): return (x-x.mean(-1,keepdims=True))/jnp.sqrt(x.var(-1,keepdims=True)+1e-5)*p["g"]+p["o"]
def lnp(d=D): return {"g":jnp.ones(d),"o":jnp.zeros(d)}
def init(key):
    k=iter(jax.random.split(key,40)); p={"v":dense(next(k),1024,D),"a":dense(next(k),768,D),"in":lnp(),"out":lnp(),"h":dense(next(k),D,1,.1)}
    p["b"]=[{"n1":lnp(),"c":jax.random.normal(next(k),(9,1,D))*.05,"c1":dense(next(k),D,2*D),"c2":dense(next(k),D,D,.5),"n2":lnp(),"q":dense(next(k),D,3*D),"o":dense(next(k),D,D,.5),"n3":lnp(),"f1":dense(next(k),D,2*D),"f2":dense(next(k),2*D,D,.5)} for _ in range(B)]
    return p
def drop(k,x,r): return x if k is None else x*jax.random.bernoulli(k,1-r,x.shape)/(1-r)
def forward(p,v,a,m,key=None,r=.2):
    """v: N,T,1024  a: N,T,768  m: N,T (1 where there is video) -> N,T"""
    ks=[None]*20 if key is None else list(jax.random.split(key,20)); M=m[...,None]
    if key is not None:  # sometimes only picture or only sound, and always a little noise
        g=jax.random.uniform(ks[0],(v.shape[0],1,1)); v=(v+.4*jax.random.normal(ks[1],v.shape))*(g>.12); a=(a+.3*jax.random.normal(ks[2],a.shape))*(g<.88)
    x=ln(p["in"],ap(p["v"],drop(ks[3],v,r))+ap(p["a"],drop(ks[4],a,r)))*M
    for i,b in enumerate(p["b"]):
        y=ap(b["c1"],ln(b["n1"],x)); y=(y[...,:D]*jax.nn.sigmoid(y[...,D:]))*M
        y=jax.lax.conv_general_dilated(y,b["c"],(1,),"SAME",rhs_dilation=(2**i,),dimension_numbers=("NWC","WIO","NWC"),feature_group_count=D)
        x=x+drop(ks[5+3*i],ap(b["c2"],jax.nn.silu(y)),r)*M
        q,k_,w=[z.reshape(*z.shape[:2],H,-1).transpose(0,2,1,3) for z in jnp.split(ap(b["q"],ln(b["n2"],x)),3,-1)]
        s=q@k_.transpose(0,1,3,2)/np.sqrt(D/H)+(m[:,None,None,:]-1)*1e9
        y=(jax.nn.softmax(s)@w).transpose(0,2,1,3).reshape(x.shape); x=x+drop(ks[6+3*i],ap(b["o"],y),r)*M
        x=x+drop(ks[7+3*i],ap(b["f2"],jax.nn.gelu(ap(b["f1"],ln(b["n3"],x)))),r)*M
    return ap(p["h"],ln(p["out"],x))[...,0]*m
def size(p): return sum(x.size for x in jax.tree.leaves(p))
