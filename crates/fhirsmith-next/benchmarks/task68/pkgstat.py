import json, os, sys, collections
for d in sys.argv[1:]:
    tot=collections.Counter(); cnt=collections.Counter()
    p=d+'/package' if os.path.isdir(d+'/package') else d
    for f in os.listdir(p):
        if not f.endswith('.json'): continue
        try: r=json.loads(open(p+'/'+f,'rb').read())
        except Exception: continue
        t=r.get('resourceType')
        if t not in ('ValueSet','CodeSystem','ConceptMap'): continue
        cnt[t]+=1
        both = t=='ValueSet' and 'compose' in r and 'expansion' in r
        for k,v in r.items():
            key=t+'.'+k
            if k=='expansion': key+=' (compose present)' if both else ' (no compose)'
            if k in ('expansion','compose','concept','group'):
                tot[key]+=len(json.dumps(v,separators=(',',':')))
            else: tot[t+'.other']+=len(json.dumps(v,separators=(',',':')))
        if t=='ValueSet':
            cnt['contains rows']+=len(r.get('expansion',{}).get('contains',[]))
            cnt['compose concepts']+=sum(len(i.get('concept',[])) for i in r.get('compose',{}).get('include',[]))
    print(os.path.basename(d), dict(cnt))
    for k,v in tot.most_common(): print(f"   {k:45s} {v/1e6:9.1f} MB compact JSON")
