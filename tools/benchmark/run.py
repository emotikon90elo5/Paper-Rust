#!/usr/bin/env python3
"""Compares Paper-RS with Paper on this computer. See README.md."""
import argparse,atexit,glob,hashlib,json,os,re,shutil,subprocess,threading,time,urllib.request
HERE=os.path.dirname(os.path.abspath(__file__)); REPO=os.path.dirname(os.path.dirname(HERE)); WORK=HERE+'/work'
JAVA=os.environ.get('BENCH_JAVA','/usr/lib/jvm/java-25-openjdk-amd64/bin/java'); PORT='25599'; HZ=os.sysconf('SC_CLK_TCK')
SHA='4f241ca112ac83c862ef6ccb06fa9b6f89a2e65a3ca20d0d3e0ab90815683a80' # Paper 26.3 build 278
PAPER=f'https://fill-data.papermc.io/v1/objects/{SHA}/paper-26.3-278.jar'
PROPERTIES=dict(line.split('=') for line in """online-mode=false
server-ip=127.0.0.1
server-port=25599
level-seed=12345
view-distance=10
simulation-distance=10
gamemode=creative
force-gamemode=true
allow-flight=true
max-players=100
difficulty=easy
spawn-protection=0
white-list=false
enforce-whitelist=false""".split('\n'))
def folder(kind): return WORK+('/rs' if kind=='rs' else '/paper')
def edit(path,*changes):
    t=open(path).read()
    for a,b in changes:
        t,n=re.subn(a,b,t); assert n,(path,a)
    open(path,'w').write(t)
def setup(kind,plugins):
    d=folder(kind); os.makedirs(d+'/config',exist_ok=True)
    open(d+'/server.properties','w').write(''.join(f'{k}={v}\n' for k,v in PROPERTIES.items()))
    # The same jars for both servers; the plugins' own data is made anew.
    shutil.rmtree(d+'/plugins',ignore_errors=True); os.makedirs(d+'/plugins')
    for jar in glob.glob(plugins+'/*.jar') if plugins else []: shutil.copy(jar,d+'/plugins')
    if kind=='rs':
        open(d+'/config/paper-rs.toml','w').write(f'[plugins]\njava = "{JAVA}"\nhost-dir = "{REPO}/plugin-host/host/target"\n'); return
    jar=d+'/paper.jar'
    if not os.path.exists(jar):
        # PaperMC refuses clients that do not say what they are.
        request=urllib.request.Request(PAPER,headers={'User-Agent':'paper-rs-benchmark/1.0'})
        data=urllib.request.urlopen(request,timeout=120).read(); assert hashlib.sha256(data).hexdigest()==SHA
        open(jar,'wb').write(data)
    open(d+'/eula.txt','w').write('eula=true\n')
    if not os.path.exists(d+'/config/paper-global.yml'): Srv('paper').stop() # writes its configuration
    # Paper's limits on joining and on sending chunks would be measured instead of the server.
    edit(d+'/bukkit.yml',(r'connection-throttle: .*','connection-throttle: -1'))
    edit(d+'/config/paper-global.yml',(r'(player-max-chunk-(?:load|send)-rate): .*',r'\1: -1.0'))
class Srv:
    def __init__(s,kind):
        s.kind=kind; s.dir=folder(kind); s.lines=[]; s.cv=threading.Condition()
        if os.path.exists(s.dir+'/config/paper-global.yml'):
            edit(s.dir+'/config/paper-global.yml',(r'(worker-threads): .*',r'\1: '+('16' if kind=='paper16' else '-1')))
        cmd=[f'{REPO}/target/release/paper','--root',s.dir] if kind=='rs' else [JAVA,'-Xmx4G','-jar','paper.jar','--nogui']
        t0=time.time(); s.p=subprocess.Popen(cmd,cwd=s.dir,stdin=subprocess.PIPE,stdout=subprocess.PIPE,stderr=subprocess.STDOUT,text=True,errors='replace')
        atexit.register(s.p.kill)
        threading.Thread(target=s.read,daemon=True).start()
        assert s.wait(r'Done \(',120),s.lines[-20:]; s.start=time.time()-t0
    def read(s):
        for l in s.p.stdout:
            with s.cv: s.lines.append(re.sub(r'\x1b\[[0-9;]*m','',l.rstrip())); s.cv.notify_all()
    def wait(s,rx,to,frm=0):
        end=time.time()+to
        with s.cv:
            while True:
                for l in s.lines[frm:]:
                    if re.search(rx,l): return l
                if time.time()>end: return None
                s.cv.wait(0.5)
    def cmd(s,c): s.p.stdin.write(c+'\n'); s.p.stdin.flush()
    def ask(s,c,rx,to=15): n=len(s.lines); s.cmd(c); return s.wait(rx,to,n)
    def pids(s):
        out=[s.p.pid]
        for p in out:
            for t in glob.glob(f'/proc/{p}/task/*/children'):
                try: out+=[int(c) for c in open(t).read().split() if int(c) not in out]
                except FileNotFoundError: pass
        return out
    def cpu1(s,p):
        f=open(f'/proc/{p}/stat').read().rsplit(')',1)[1].split(); return (int(f[11])+int(f[12]))/HZ
    def cpu(s): return sum(s.cpu1(p) for p in s.pids())
    def rss1(s,p): return int(re.search(r'VmRSS:\s+(\d+)',open(f'/proc/{p}/status').read()).group(1))/1024
    def rss(s): return sum(s.rss1(p) for p in s.pids())
    def mspt(s):
        # 10 s average is the second figure of both servers
        l=s.ask('mspt',r'[\d.]+/[\d.]+/[\d.]+|last 5s, 10s, 1m: [\d.]+'); l=l.split('INFO]:')[1]
        m=re.findall(r'([\d.]+)/([\d.]+)/([\d.]+)',l)
        if m: return float(m[1][0]),l
        return float(re.findall(r'[\d.]+',l.split('1m:')[1])[1]),l
    def stop(s):
        s.cmd('stop')
        try: s.p.wait(60)
        except subprocess.TimeoutExpired: s.p.kill(); print('KILLED ON STOP')
def bot(mode,n,view,secs,zone=0):
    b=subprocess.Popen([HERE+'/bot/target/release/bot',mode,PORT,str(n),str(view),str(secs),str(zone)],stdout=subprocess.PIPE,stderr=open(WORK+'/bot.err','a'),text=True)
    l=b.stdout.readline().strip(); assert l=='JOINED',l; return b
def measure(s,secs):
    c=s.cpu(); t=time.time(); time.sleep(secs); cpu=(s.cpu()-c)/(time.time()-t)*100
    m,raw=s.mspt(); return dict(mspt=m,cpu=round(cpu,1),rss=round(s.rss()),raw=raw.strip(),procs=[round(s.rss1(p)) for p in s.pids()])
def cycle(kind,warm,meas,load=True):
    d=folder(kind); r={'kind':kind}
    for w in glob.glob(d+'/world*'): shutil.rmtree(w)
    s=Srv(kind); r['start_new']=round(s.start,2); time.sleep(6); r['rss_idle']=round(s.rss())
    for g,z in (('gen',3000),('gen2',33000)):
        b=bot('gen',8,10,90,z); time.sleep(3); c=s.cpu()
        for i in range(8): s.cmd(f'minecraft:tp Bot{i} {3000+i*1600} 200 {z}')
        l=b.stdout.readline().split(); r[g]=dict(chunks=int(l[1]),s=float(l[2]),rate=round(int(l[1])/float(l[2]),1),per=l[3],cpu_s=round(s.cpu()-c,1)); b.wait(); time.sleep(2)
    r['rss_gen']=round(s.rss()); s.stop()
    if load:
        s=Srv(kind); r['start_old']=round(s.start,2)
        b=bot('load',20,10,warm*2+meas*2+40)
        for i in range(20): s.cmd(f'minecraft:tp Bot{i} {i%5*20-40} 160 {i//5*20-40}')
        time.sleep(warm); r['A']=measure(s,meas)
        for i in range(1000): s.cmd(f'minecraft:summon minecraft:chicken {i%32*3-48} 150 {i//32*3-48}')
        time.sleep(15); r['B']=measure(s,meas)
        l=s.ask('minecraft:kill @e[type=minecraft:chicken]',r'kill.success|Killed|No entity'); r['killed']=l and l.split('INFO]:')[-1].strip()
        l=s.ask('list',r'players online'); r['online']=l and re.search(r'\d+',l.split('INFO]:')[1]).group()
        b.kill(); s.stop()
        r['enabled']=sorted({m.group(1) for l in s.lines for m in [re.search(r'\] Enabling (\w+) v',l)] if m}); r['unknown']=sum('Unknown' in l for l in s.lines); r['moved']=sum('moved ' in l for l in s.lines); r['bad']=[l for l in s.lines if re.search(r"ERROR|Can't keep up|behind",l)][:5]
    print(json.dumps(r),flush=True); return r
if __name__=='__main__':
    a=argparse.ArgumentParser(description=__doc__)
    a.add_argument('runs',nargs='?',default='paper,rs,rs,paper',help='rs, paper or paper16 (16 chunk threads), each with -g for start and generation only')
    a.add_argument('--warm',type=int,default=40,help='seconds before the first measurement')
    a.add_argument('--measure',type=int,default=20,help='seconds of each measurement')
    a.add_argument('--plugins',help='a folder of plugin jars to run on both servers')
    a.add_argument('--accept-eula',action='store_true',help="you agree to Minecraft's EULA (https://aka.ms/MinecraftEULA); Paper needs it")
    o=a.parse_args(); runs=o.runs.split(',')
    if any(k.startswith('paper') for k in runs) and not o.accept_eula: a.error('running Paper needs --accept-eula')
    os.makedirs(WORK,exist_ok=True)
    for kind in dict.fromkeys('rs' if k.startswith('rs') else 'paper' for k in runs): setup(kind,o.plugins)
    for k in runs: cycle(k.split('-')[0],o.warm,o.measure,load='-g' not in k)
