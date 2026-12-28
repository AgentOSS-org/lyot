"""Exercise the real Linux binaries in a private temporary workspace."""
from contextlib import contextmanager
from http.client import HTTPConnection
import json
import os
from pathlib import Path
import signal
import subprocess
import sys
import tempfile
from urllib.parse import urlsplit
import unittest

ROOT=Path(__file__).resolve().parents[1]
EXE=Path(sys.argv.pop()).resolve() if len(sys.argv)>1 else ROOT/'target/release/lyot'
SERVER=EXE.with_name("lyot-server")
INBOX=(ROOT/'examples/inbox.json').read_bytes()
CHECKS=(ROOT/'examples/checks.json').read_bytes()

class TestLyot(unittest.TestCase):
    def setUp(self):
        tmp=tempfile.TemporaryDirectory()
        self.addCleanup(tmp.cleanup)
        self.root=Path(tmp.name)
        self.db=self.root/'data'
        self.env=dict(HOME=tmp.name,TMPDIR=tmp.name,PATH='/usr/bin:/bin',LYOT_HOME=str(self.db),TERM='dumb')

    def run_cli(self,*args,data=b'',exit=0):
        p=subprocess.run([EXE,*args],env=self.env,cwd=self.root,capture_output=True,input=data,timeout=12)
        self.assertEqual(p.returncode,exit,(args,p.stderr[:500]))
        if exit:
            self.assertEqual(p.stdout,b'')
            self.assertTrue(p.stderr)
        return p

    def read(self,*args,data=b''):
        return json.loads(self.run_cli('--json',*args,data=data).stdout)

    def test_offline(self):
        self.assertTrue(self.read('doctor')['ok'])
        self.assertEqual(self.read('doctor')['role'], 'client')
        server=json.loads(subprocess.check_output([SERVER,'doctor','--json'],env=self.env,cwd=self.root,timeout=12))
        self.assertTrue(server['ok'] and server['dashboard'])
        self.assertIn(b'name: lyot',self.run_cli('skill').stdout)
        self.assertIn(b'lyot run',self.run_cli('--help').stdout)
        o=self.read('--stateless',data=INBOX)['output']
        self.assertEqual((o['input_tokens'],o['output_tokens']),(137,23))
        self.assertEqual(o,self.read('demo')['output'])
        variants=self.read('--stateless','benchmark',data=INBOX)
        self.assertEqual(next(x for x in variants if x['format']=='compact')['output_tokens'],77)
        self.assertEqual(self.read('demo','--tokenizer','cl100k_base')['output']['output_tokens'],23)
        self.assertFalse(self.db.exists())

    def test_single_pull_example(self):
        result=subprocess.check_output([sys.executable,ROOT/'examples/replay.py',EXE],
                                       cwd=self.root,env=self.env,timeout=20)
        self.assertIn(b'One pull. Original view restored.',result)

    def test_replay_and_field_recovery(self):
        run=self.read('--source','inbox','--cache-hours','1',data=INBOX)
        ident=run['entry']['id']
        self.assertIn('/conversations/*/messages/*/id',self.read('inspect',ident)['omitted'])
        self.assertEqual(self.read('search','passed on Linux','--since','1h')[0]['id'],ident)
        self.assertEqual(self.run_cli('raw',ident).stdout,INBOX)
        before=self.read('history')[0]['reads']
        self.run_cli('show',ident,'--field','/missing',exit=4)
        self.assertEqual(self.read('history')[0]['reads'],before)
        path='/conversations/0/messages/0/id'
        for _ in range(2):
            self.assertEqual(self.read('show',ident,'--field',path),1)
        self.assertEqual(self.read('suggest'),[dict(field='id',path=path,source='inbox',reads=2)])
        self.assertEqual(self.read('add','inbox','id')['version'],1)
        diff=self.read('diff',ident)
        self.assertEqual(diff['before'],run['output'])
        self.assertIn('#1 @build',diff['after']['text'])
        self.assertEqual(self.read('replay',ident)['output'],diff['after'])
        self.assertEqual(self.read('replay',ident,'--original')['output'],run['output'])
        self.assertEqual(json.loads(self.run_cli('replay',ident,'--format','compact').stdout),json.loads(INBOX))
        self.read('undo','inbox')
        self.assertEqual(self.read('replay',ident)['output'],run['output'])
        self.assertEqual(self.read('history','--workspace','elsewhere'),[])
        self.run_cli('raw',ident,'--workspace','elsewhere',exit=4)
        self.read('settings','--max-entries','700')
        self.assertEqual(self.run_cli('raw',ident).stdout,INBOX)
        self.run_cli('settings','--retention-hours','0',exit=2)
        self.read('settings','--retention-hours','0','--yes')
        self.assertEqual(self.read('suggest'),[])
        self.run_cli('raw',ident,exit=4)
        self.read('delete',ident)
        self.assertEqual(self.read('history'),[])

    def test_default_privacy(self):
        secret=b'sentinelPrivacy171385'
        data=b'{"a":"'+secret+b'"}'
        run=self.read('--source','safe',data=data)
        self.assertFalse(run['entry']['cached'])
        self.run_cli('raw',run['entry']['id'],exit=4)
        self.assertEqual(self.read('search',secret.decode()),[])
        self.assertEqual(self.db.stat().st_mode&0o777,0o700)
        for f in self.db.iterdir():
            self.assertNotIn(secret,f.read_bytes())
            self.assertEqual(f.stat().st_mode&0o777,0o600)

    def test_profiles(self):
        self.read('profile','update','ci','--rows','/checks','--include','name,result','--format','table')
        self.read('rename','ci','name','job')
        self.read('transform','ci','result','upper')
        report=self.read('ci',data=CHECKS)['output']
        self.assertEqual(json.loads(report['text']),{'columns':['job','result'],'rows':[['unit','PASSED'],['lint','FAILED']]})
        self.read('remove','ci','result')
        self.assertEqual(json.loads(self.run_cli('ci',data=CHECKS).stdout)['columns'],['job'])
        self.read('add','ci','run')
        self.assertEqual(len(self.read('profile','versions','ci')),5)
        self.run_cli('profile','update','ci','--expected','1','--format','lines',exit=5)
        rules=self.root/'rule.json'
        rules.write_bytes(self.run_cli('profile','export','ci').stdout)
        self.read('profile','import','copy',str(rules))
        self.assertEqual(self.read('profile','show','copy')['profile'],json.loads(rules.read_text()))
        self.assertEqual(json.loads(self.run_cli('--rules',str(rules),'--format','compact',data=CHECKS).stdout)[0],{'job':'unit','run':7842})
        linked=self.root/'linked.json'
        linked.symlink_to(rules)
        self.run_cli('--rules',str(linked),data=CHECKS,exit=2)
        self.read('reset','ci')
        default_view = self.read('ci',data=CHECKS)['output']
        self.assertEqual(default_view, self.read('--stateless',data=CHECKS)['output'])
        self.assertEqual(default_view['omitted'],[])
        table=json.loads(default_view['text'])
        self.assertEqual(table['list'],'checks')
        records=[dict(zip(table['columns'], row, strict=True)) for row in table['rows']]
        self.assertEqual(records,json.loads(CHECKS)['checks'])
        self.assertEqual(json.loads(self.run_cli('ci','--format','compact',data=CHECKS).stdout),json.loads(CHECKS))

    def test_reject_and_recover(self):
        for data in [b'{}{}',b'{"x":1,"x":2}',b'\xff',b'["privateExample",',b'0'*((16<<20)+1)]:
            err=self.run_cli('--json',data=data,exit=2).stderr
            self.assertEqual(json.loads(err)['error']['code'],'E_INVALID')
            self.assertNotIn(b'privateExample',err)
        self.run_cli('--rows','/checks','--keep','name,absent',data=CHECKS,exit=2)
        self.run_cli('--max-tokens','22',data=INBOX,exit=2)
        self.assertEqual(self.read('history'),[])
        self.assertEqual(self.read('--max-tokens','23',data=INBOX)['output']['output_tokens'],23)

    def test_run_and_scope_boundaries(self):
        tool=self.root/'gh'
        tool.write_text('#!/bin/sh\necho \'[{"title":"clean","private":"hidden"}]\'\n')
        tool.chmod(0o700)
        self.read('profile','update','gh.pr.list','--include','title')
        res=self.read('run','--',str(tool),'pr','list','--json','title','$(touch leaked)')
        self.assertEqual(res['source'],'gh.pr.list')
        self.assertNotIn('hidden',res['output']['text'])
        self.assertFalse((self.root/'leaked').exists())
        for args in [('alpha','run','--','touch','leaked'),('clear','--source','gh.pr.list','--yes'),('alpha','clear','--yes'),('clear','--yes','--keep','name')]:
            self.run_cli(*args,exit=2)
        self.assertFalse((self.root/'leaked').exists())
        self.assertEqual(self.read('stats')['runs'],1)
        for cmd in ['echo "{}"; echo sensitive >&2; exit 5','sleep 8','yes x']:
            err=self.run_cli('run','--timeout','1','--','sh','-c',cmd,exit=1).stderr
            self.assertNotIn(b'sensitive',err)
        self.assertEqual(self.read('stats')['runs'],1)
        self.read('clear','--yes')
        self.assertEqual(self.read('history'),[])

    @contextmanager
    def service(self,command):
        with subprocess.Popen([SERVER,command],env=self.env,cwd=self.root,stdout=subprocess.PIPE,stderr=subprocess.PIPE,text=True) as process:
            try:
                u=urlsplit(process.stdout.readline().strip())
                self.assertEqual(u.hostname,'127.0.0.1')
                yield u
            finally:
                process.send_signal(signal.SIGTERM)
                try: process.wait(timeout=5)
                except subprocess.TimeoutExpired:
                    process.kill()
                    raise

    def request(self,url,method,path,headers=None,body=None):
        conn=HTTPConnection(url.netloc,timeout=8)
        try:
            conn.request(method,path,body,headers or {})
            r=conn.getresponse()
            return r.status,r.headers,r.read()
        finally: conn.close()

    def test_loopback(self):
        with self.service('ui') as url:
            hdr={'Origin':'http://'+url.netloc,'Content-Type':'application/json','X-Lyot':'1'}
            def api(name,body,extra=None):
                return self.request(url,'POST','/api/'+name,{**hdr,**(extra or {})},json.dumps(body))
            self.assertEqual(api('trend',{"source":"inbox"})[0],401)
            self.assertEqual(api('usage',{})[0],401)
            self.assertEqual(self.request(url,'GET','/',{'Host':'invalid.test'})[0],403)
            self.assertFalse(url.query)
            self.assertTrue(url.fragment.startswith('key='))
            alias = {'Host': 'localhost:' + str(url.port)}
            status,h,_=self.request(url,'GET','/',alias)
            self.assertEqual(status,307)
            self.assertEqual(h['Location'],hdr['Origin']+'/')
            self.assertEqual(api('usage',{},alias)[0],403)
            self.assertEqual(self.request(url,'GET','/',{'Host':'localhost:1'})[0],403)
            status,h,body=self.request(url,'GET','/',{'Sec-Purpose':'prefetch'})
            self.assertEqual(status,200)
            self.assertNotIn('Set-Cookie',h)
            self.assertNotIn(url.fragment[4:].encode(),body)
            claim={'X-Lyot-Key':url.fragment[4:]}
            for origin in ('https://invalid.test', 'null', ''):
                self.assertEqual(api('session',{},dict(claim,Origin=origin))[0],403)
            self.assertEqual(api('session',{},dict(claim,**alias))[0],403)
            self.assertEqual(api('session',{}, {'X-Lyot-Key':'invalid'})[0],401)
            self.assertEqual(self.request(url,'GET','/api/session',claim)[0],403)
            status,h,_=api('session',{},claim)
            self.assertEqual(status,204)
            self.assertIn('HttpOnly',h['Set-Cookie'])
            self.assertIn('SameSite=Strict',h['Set-Cookie'])
            self.assertIn('Path=/api',h['Set-Cookie'])
            self.assertEqual(api('session',{},claim)[0],401)
            self.assertEqual(api('trend',{"source":"inbox"})[0],401)
            self.assertEqual(api('usage',{})[0],401)
            hdr['Cookie']=h['Set-Cookie'].split(';')[0]
            self.assertEqual(api('usage',{},dict(Origin='https://invalid.test'))[0],403)
            self.assertEqual(api('clear',{}, {'X-Lyot':'0'})[0],403)
            self.assertEqual(self.request(url,'GET','/api/identity')[0],200)
            self.assertEqual(api('usage',{'limit':101})[0],400)
            for private in ('state','get','record','history','replay','clear','run','save'):
                self.assertEqual(api(private,{})[0],404)
            self.read("--source","inbox",data=INBOX)
            status,_,body=api('usage',{})
            self.assertEqual(status,200)
            overview=json.loads(body)
            self.assertTrue(overview["local"])
            self.assertNotIn("history", overview)
            self.assertEqual(overview["totals"]["calls"],1)
            self.assertEqual(overview["rows"][0]["name"],"inbox")
            status,_,body=api("trend",{"source":"inbox","days":7})
            self.assertEqual(status,200)
            self.assertEqual(len(json.loads(body)["points"]),7)
            self.assertEqual(json.loads(body)["points"][-1]["calls"],1)
            self.assertNotIn(b"@build",body)

    def test_site_privacy(self):
        with self.service('site') as url:
            self.assertEqual(self.request(url,'GET','/pricing')[0],404)
            route='/api/interest'
            headers={'Origin':'http://'+url.netloc,'Content-Type':'application/x-www-form-urlencoded'}
            sample='email=demo%40example.test'
            self.assertEqual(self.request(url,'POST',route,{},sample)[0],403)
            for invalid in ['email=wrong%40example.test',sample+'&product=elsewhere']:
                self.assertEqual(self.request(url,'POST',route,headers,invalid)[0],400)
            r=self.request(url,'POST',route,headers,sample)
            self.assertEqual(r[0],200)
            self.assertEqual(self.request(url,'POST',route,headers,sample)[2],r[2])
            self.assertEqual(self.request(url,'POST',route+'/confirm',headers,'token=bad')[0],400)
            for _ in range(10):r=self.request(url,'POST',route,headers,sample)
            self.assertEqual(r[0],429)
        self.assertFalse(self.db.exists())

if __name__=='__main__':unittest.main(verbosity=2)
