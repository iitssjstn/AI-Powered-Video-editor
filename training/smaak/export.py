import pickle,sys,numpy as np
p,am=pickle.load(open(sys.argv[1],'rb')); o={"mean":am[0],"spread":am[1],"blocks":np.array(len(p["b"]))}
def put(n,x):
    for k,v in x.items():
        if isinstance(v,dict): put(n+k+".",v)
        elif isinstance(v,list): [put(f"{n}{k}{i}.",e) for i,e in enumerate(v)]
        else: o[n+k]=np.asarray(v,np.float32)
put("",p); o.pop("v.w"); np.savez_compressed(sys.argv[2],**{k:(v.astype(np.float16) if v.ndim>1 else v) for k,v in o.items()}); print(len(o))
