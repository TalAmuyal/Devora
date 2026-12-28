import json,os,subprocess,sys,tempfile,time
W='''
import json,sys
for i in range(20000):
    with open(sys.argv[1],"a") as stream:
        stream.write(json.dumps({"kind":"start","args":"x"*int(sys.argv[2])})+"\\n")
'''
for size in (100,1500,6000,9000,30000):
    p=tempfile.mktemp(); open(p,'w').close()
    w=subprocess.Popen([sys.executable,'-c',W,p,str(size)]); reads=torn=0; cuts=set()
    pos=0
    with open(p,'rb') as f:
        while w.poll() is None:
            f.seek(0,2); end=f.tell()
            f.seek(max(0,end-1)); last=f.read(1); reads+=1
            if end and last!=b'\n': torn+=1; cuts.add(end%4096)
    print(size,'reads',reads,'torn',torn,'cut offsets mod 4096',sorted(cuts)[:6]); os.unlink(p)
