import json,re,time,numpy as np,pyarrow.parquet as pq
from concurrent.futures import ThreadPoolExecutor
from remote import Remote
B="https://huggingface.co/datasets/HuggingFaceFV/finevideo/resolve/main/data/train-%05d-of-01357.parquet"
want=['json.content_parent_category','json.content_fine_category','json.duration_seconds','json.original_video_filename','json.timecoded_text_to_speech','json.youtube_channel','json.youtube_title','json.text_to_speech_word_count']
sec=lambda s:(lambda p:int(p[0])*3600+int(p[1])*60+float(p[2]))(s.split(':'))
def one(s):
    for k in range(4):
        try:
            f=pq.ParquetFile(Remote(B%s,block=2**17)); n=[f.metadata.row_group(0).column(i).path_in_schema for i in range(f.metadata.num_columns)]
            t=f.read(columns=[c for c in n if any(c.startswith(w) for w in want)]).to_pylist(); out=[]
            for r in t:
                j=r['json']; seg=j.get('timecoded_text_to_speech') or []
                try: L=[[round(sec(x['start']),2),round(sec(x['end']),2),x['text'].strip()] for x in seg if x['text'].strip()]
                except Exception: continue
                if len(L)>=15: out.append(dict(id=j['original_video_filename'][:-4],cat=j['content_parent_category'],fine=j['content_fine_category'],sec=j['duration_seconds'],channel=j.get('youtube_channel'),title=j.get('youtube_title'),lines=L))
            return s,out
        except Exception as e: err=e; time.sleep(8*(k+1))
    return s,str(err)[:100]
S=[int(x) for x in np.random.default_rng(11).permutation(1357)[:420]]; t=time.time(); n=0
with ThreadPoolExecutor(5) as ex, open('tx.jsonl','w') as o:
    for i,(s,r) in enumerate(ex.map(one,S)):
        if isinstance(r,str): print('fout',s,r,flush=True); continue
        for x in r: o.write(json.dumps(x,ensure_ascii=False)+'\n'); n+=1
        if i%10==0: o.flush(); print(i,n,round(time.time()-t),'s',flush=True)
print('klaar',n)
