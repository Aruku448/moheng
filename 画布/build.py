from pathlib import Path
import json,re,os
from urllib.parse import unquote
base=Path(__file__).resolve().parent
root=base.parents[1]/'kairo'
files={}
for path,dirs,names in os.walk(root):
    dirs[:]=[d for d in dirs if not d.startswith('.') and d!='__pycache__']
    for n in sorted(names):
        p=Path(path)/n
        if p.is_symlink() or n.startswith('.') or not p.is_file():continue
        k=p.relative_to(root).as_posix()
        files[k]=p.read_text() if p.suffix in ['.md','.txt','.ttml'] else ''
refs=[]
for k,s in files.items():
    if not k.endswith('.md'):continue
    for i,line in enumerate(s.splitlines(),1):
        for a in re.findall(r'\]\(([^)]+)\)',line):
            target=os.path.normpath(os.path.join(os.path.dirname(k),unquote(a.strip('<>').split('#')[0])))
            if target in files and target!=k:refs.append([k,target,i,line])
tracks=[]
lineage=json.loads((root/'lineage.json').read_text())
for i,t in enumerate(json.loads((root/'sequence.json').read_text()),1):
    key=t['id']
    m=re.search(r'^### '+f'{i:02}'+r'\s+\[(.*?)\]\(listen.html#'+key+r'\)\s+(\d+:\d+)',files['journey-v.md'],re.M)
    def section(k):
        return re.split(r'^##+ ',re.split('^### '+f'{i:02}'+r'\s+',files[k],flags=re.M)[1],flags=re.M)[0].partition('\n')[2].strip()
    sub='verses-iv-player/'+t['file'][:-4]+'ttml'
    tracks.append([key,*m.groups(),lineage.get(key,{}).get('note',''),section('verses-iv.md'),section('journey-v.md'),sub if sub in files else None])
print(len(files),len(refs),len(tracks),sum(bool(t[-1]) for t in tracks))
data=json.dumps([files,refs,tracks],ensure_ascii=False).replace('<','\\u003c')
(base/'Kairo.html').write_text((base/'template.html').read_text().replace('/*DATA*/',data))
