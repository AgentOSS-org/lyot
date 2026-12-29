"""Local contract lifecycle, failure isolation and revision races against the CLI."""
from concurrent.futures import ThreadPoolExecutor
from pathlib import Path
import json
import sqlite3
import subprocess
import sys
import tempfile
import unittest

ROOT = Path(__file__).resolve().parents[1]
BIN = Path(sys.argv.pop(1)).resolve() if len(sys.argv)>1 else ROOT / 'target/release/lyot'
REPORT = (ROOT/'examples/build-report.json').read_bytes()
UPDATED = REPORT.replace(b'"error":', b'"message":')
ROW = {"job":"deploy","error":"down"}
sys.path.insert(0,str(ROOT/"examples"))
from team_demo import sandbox

SOURCE = "ci.release"
TRUSTED = {"failures":[ROW]}
MOVED = {"failures":[{"job":"deploy","message":"down"}]}
AGENT = ("--agent","triage","--reason","Verified the producer renamed this field")
REPAIR = ("schema","repair",SOURCE,"--from","error","--to","message")
APPLY = ("--apply","--guard","1","--expected","1",*AGENT)


class Guarded(unittest.TestCase):
    def setUp(self):
        self.root=Path(self.enterContext(tempfile.TemporaryDirectory()))
        self.env=dict(HOME=str(self.root),LYOT_HOME=str(self.root/"data"),PATH="/usr/bin:/bin")

    def invoke(self,*args,data=b''):
        raw=data if isinstance(data,bytes) else json.dumps(data).encode()
        return subprocess.run([BIN,'--json',*args],input=raw,env=self.env,cwd=self.root,capture_output=True,timeout=35)

    def cli(self,*args,data=b'',exit=0):
        result=self.invoke(*args,data=data)
        self.assertEqual(result.returncode,exit,(args,result.stderr[:350]))
        if exit:
            self.assertEqual(result.stdout,b'')
            return json.loads(result.stderr)["error"]
        return json.loads(result.stdout)

    def setup_guard(self,data=TRUSTED):
        self.cli('profile','update',SOURCE,'--rows','/failures','--keep','job,error','--format','table')
        return self.cli('schema','learn',SOURCE,data=data)

    def test_large_sample_repair_and_rollback(self):
        start=self.setup_guard(REPORT)
        self.assertEqual(start["sample"]["input"],8826)
        self.assertEqual(start["sample"]["output"],30)
        before=self.cli(SOURCE,data=REPORT)["output"]
        self.assertEqual(self.cli(SOURCE,data=UPDATED,exit=2)["code"],"E_DRIFT")
        delta=self.cli("schema","diff",SOURCE,data=UPDATED)
        self.assertFalse(delta["compatible"])
        self.assertEqual(delta["drift"]["count"],2)
        self.assertEqual(delta["rename_candidate"]["to"],"message")
        preview=self.cli(*REPAIR,data=UPDATED)
        self.assertFalse(preview["applied"])
        self.assertEqual(len(self.cli("schema","history",SOURCE)),1)
        self.assertEqual(self.cli("usage")["totals"]["calls"],1)
        result=self.cli(*REPAIR,*APPLY,data=UPDATED)
        self.assertEqual(result["profile"]["rename"],{"message":"error"})
        self.assertEqual(result["guard"],2)
        self.assertEqual(self.cli(SOURCE,data=UPDATED)["output"]["text"],before["text"])
        self.cli(SOURCE,data=REPORT,exit=2)
        changes=self.cli("profile","changes",SOURCE)
        self.assertEqual(changes["input_schema"]["before"],start["fingerprint"])
        self.assertEqual(changes["input_schema"]["after"],result["fingerprint"])
        self.assertEqual(changes["agent"],"triage")
        self.assertEqual(changes["mapping"],{"from":"error","to":"message"})
        restored=self.cli("schema","rollback",SOURCE,"--to","1","--guard","2","--expected","2",*AGENT)
        self.assertEqual(restored["fingerprint"],start["fingerprint"])
        self.assertEqual(restored["profile_version"],3)
        self.assertEqual(self.cli(SOURCE,data=REPORT)["output"]["text"],before["text"])
        self.assertEqual(self.cli("usage")["totals"]["calls"],3)

    def test_added_missing_partial_type_change_and_empty(self):
        self.setup_guard()
        self.assertEqual(json.loads(self.cli(SOURCE,data={"failures":[]})["output"]["text"])["rows"],[])
        for sample,kind in [
            ({"failures":[dict(ROW,new="do-not-keep")]},"added"),
            ({"failures":[{"job":"build"}]},"missing"),
            ({"failures":[ROW,{"job":"scan"}]},"missing_in_some"),
            ({"failures":[ROW,dict(ROW,error=None)]},"type"),
            ({"failures":[dict(ROW,error={"code":500})]},"type"),
            ({"failures":ROW},"type"),
            ({"moved":[ROW]},"missing"),
        ]:
            self.assertEqual(self.cli(SOURCE,data=sample,exit=2)["code"],"E_DRIFT")
            diff=self.cli('schema','diff',SOURCE,data=sample)
            self.assertIn(kind,[d["kind"] for d in diff["drift"]["changes"]])
            self.assertFalse(diff["compatible"])
        self.assertEqual(len(self.cli("history")),1)
        self.assertEqual(self.cli('usage')["totals"]["calls"],1)

    def test_errors_name_the_fields_and_the_source(self):
        data={"orders":[{"id":1,"city":"private-value","status":"paid"}]}
        self.cli("profile","update",SOURCE,"--rows","/orders","--keep","id,ctiy")
        for command in (("schema","learn",SOURCE),(SOURCE,)):
            error=self.cli(*command,data=data,exit=2)
            self.assertIn("Missing field at row 1, column 2",error["message"])
            self.assertIn('No field is called "ctiy". Did you mean "city"?',error["hint"])
            self.assertIn("Fields: city, id, status",error["hint"])
            self.assertNotIn("private-value",str(error))
        self.cli("profile","update",SOURCE,"--keep","id,status")
        self.cli("schema","learn",SOURCE,data=data)
        for sample,said in (
            ({"orders":[{"id":1,"city":"private-value","state":"paid"}]},'(2 changes): missing "orders.status"; new "orders.state". Did you mean "orders.state"? Output withheld.'),
            ({"orders":[{"id":1,"city":"private-value","statuss":"paid"}]},'new "orders.statuss". Did you mean "orders.statuss"? Output'),
            ({"orders":[dict(data["orders"][0],extra={"note":"private-value"})]},'(2 changes): new "orders.extra". Output'),
            ({"orders":[{"id":"private-value","city":"x","status":"x"}]},'(1 change): different type "orders.id".'),
            ({"orders":[data["orders"][0],{"id":1,"city":"x"}]},'missing in some records "orders.status".'),
            (["private-value"],'different type the whole input'),
        ):
            error=self.cli(SOURCE,data=sample,exit=2)
            self.assertEqual(error["code"],"E_DRIFT")
            self.assertIn(said,error["message"])
            self.assertIn("lyot schema diff ci.release with",error["message"])
            self.assertNotIn("SOURCE",str(error))
            self.assertNotIn("private-value",str(error))
        # The host hook keeps field names out of its errors.
        hook=self.cli("present",SOURCE,data={"orders":[{"id":1,"city":"x"}]},exit=2)
        self.assertIn("lyot schema diff ci.release with",hook["message"])
        self.assertNotIn("status",str(hook))
        # A wide change stays short.
        wide={f"field_{i:02}":i for i in range(40)}
        self.cli("schema","learn",SOURCE,"--guard","1","--expected","2",data={"orders":[dict(data["orders"][0],**wide)]})
        error=self.cli(SOURCE,data=data,exit=2)["message"]
        self.assertIn('"orders.field_04"; 35 more.',error)
        self.assertNotIn("field_05",error)

    def test_repair_says_what_to_do_about_a_nested_field(self):
        def rows(key):
            return {"items":[{"id":1,"user":{key:"private-value"}},{"id":2,"user":{key:"x"}}]}
        self.cli("profile","update",SOURCE,"--rows","/items","--keep","id,user.login","--format","table")
        self.cli("schema","learn",SOURCE,data=rows("login"))
        drift=self.cli(SOURCE,data=rows("handle"),exit=2)["message"]
        self.assertIn('missing "items.user.login"; new "items.user.handle".',drift)
        for old,new in (("user.login","user.handle"),("login","handle")):
            error=self.cli("schema","repair",SOURCE,"--from",old,"--to",new,data=rows("handle"),exit=2)
            self.assertIn("cannot rename a nested field yet",error["message"])
            self.assertNotIn("private-value",str(error))
        # The two commands it prints work as they are.
        steps=[line.split() for line in error["hint"].splitlines() if line.startswith("  lyot ")]
        self.assertEqual([step[1:3] for step in steps],[["profile","update"],["schema","learn"]])
        self.cli(*steps[0][1:])
        self.cli(*steps[1][1:steps[1].index("<")],data=rows("handle"))
        view=json.loads(self.cli(SOURCE,data=rows("handle"))["output"]["text"])
        self.assertEqual(view["rows"],[[1,"private-value"],[2,"x"]])

    def test_the_way_out_of_a_refused_repair_or_a_lone_undo(self):
        self.cli("profile","update",SOURCE,"--rows","/failures","--keep","job,error")
        self.cli("schema","learn",SOURCE,data=REPORT)
        error=self.cli(*REPAIR,data=UPDATED,exit=2)
        self.assertEqual(error["message"],"Repair needs a fixed format.")
        self.assertIn(f"lyot format {SOURCE} table (or compact/lines)",error["hint"])
        self.cli("format",SOURCE,"table")
        preview=self.cli(*REPAIR,data=UPDATED)
        usage=self.cli(*REPAIR,"--apply",exit=2)["hint"]
        self.assertIn("--agent <AGENT> --reason <REASON>",usage)
        self.cli(*REPAIR,"--apply","--guard",str(preview["guard"]),"--expected",str(preview["profile_version"]),*AGENT,data=UPDATED)
        # Undo brings back the old field, which the repaired guard refuses.
        undone=self.cli("undo",SOURCE)
        self.assertIn(f"lyot schema rollback {SOURCE} --to ID --guard 2 --expected 4",undone["note"])
        self.assertEqual(self.cli(SOURCE,data=UPDATED,exit=2)["code"],"E_INVALID")
        self.cli("schema","rollback",SOURCE,"--to","1","--guard","2","--expected","4",*AGENT)
        self.cli(SOURCE,data=REPORT)
        # An ordinary undo needs no note.
        self.cli("remove",SOURCE,"job")
        self.assertNotIn("note",self.cli("undo",SOURCE))

    def test_no_learning_from_failure_or_raw_values(self):
        first={"failures":[dict(ROW,error="private-value-001")]}
        base=self.setup_guard(first)
        self.assertNotIn("private-value",str(self.cli("schema","show",SOURCE)))
        sample={"failures":[dict(ROW,private_key_002="private-value-003")]}
        error=self.cli(SOURCE,"--cache-hours","1",data=sample,exit=2)
        self.assertNotIn("private",str(error))
        self.assertNotIn("private-value",str(self.cli("schema","diff",SOURCE,data=sample)))
        self.cli("schema","learn",SOURCE,data=sample,exit=5)
        self.assertEqual(self.cli("schema","show",SOURCE)["fingerprint"],base["fingerprint"])
        self.assertEqual(self.cli("history"),[])
        self.assertEqual(self.cli("usage")["totals"]["calls"],0)
        for f in (self.root/"data").glob('*'):
            if f.is_file():
                self.assertNotIn(b'private-value',f.read_bytes())
                self.assertNotIn(b'private_key_002',f.read_bytes())

    def test_saved_conditions_follow_a_repair(self):
        def rows(key,*more):
            return {"failures":[{"job":"a",key:"down"},{"job":"b",key:"up"},*more]}
        self.cli("profile","update",SOURCE,"--rows","/failures","--keep","job,error","--format","table",
                 "--where","error!=up","--where","job!=c")
        learned=self.cli("schema","learn",SOURCE,data=rows("error"))
        self.assertLess(learned["sample"]["output"],learned["sample"]["input"])
        self.assertTrue(self.cli("schema","diff",SOURCE,data=rows("error"))["compatible"])
        view=self.cli(SOURCE,data=rows("error"))["output"]["text"]
        self.assertEqual(json.loads(view)["rows"],[["a","down"]])
        self.assertEqual(self.cli(SOURCE,data=rows("message"),exit=2)["code"],"E_DRIFT")
        self.assertEqual(self.cli("schema","diff",SOURCE,data=rows("message"))["rename_candidate"]["to"],"message")
        fixed=self.cli(*REPAIR,*APPLY,data=rows("message"))
        self.assertEqual(fixed["profile"]["where"],["message!=up","job!=c"])
        self.assertEqual(self.cli(SOURCE,data=rows("message"))["output"]["text"],view)
        self.cli("schema","rollback",SOURCE,"--to","1","--guard","2","--expected","2",*AGENT)
        self.assertEqual(self.cli("profile","show",SOURCE)["profile"]["where"],["error!=up","job!=c"])

    def test_one_concurrent_apply_and_no_reuse_after_forget(self):
        self.setup_guard()
        with ThreadPoolExecutor(max_workers=4) as pool:
            edits=list(pool.map(lambda _:self.invoke(*REPAIR,*APPLY,data=MOVED),range(4)))
        self.assertEqual(sorted(p.returncode for p in edits),[0,5,5,5])
        self.assertEqual(len(self.cli("schema","history",SOURCE)),2)
        self.cli("schema","forget",SOURCE,"--guard","1","--yes",exit=5)
        self.cli("schema","forget",SOURCE,"--guard","2",exit=2)
        self.cli("schema","forget",SOURCE,"--guard","2","--yes")
        self.assertEqual(self.cli("schema","history",SOURCE),[])
        self.assertGreater(self.cli('schema','learn',SOURCE,data=MOVED)["guard"],2)

    def test_real_producer_race_discards_output_without_retry(self):
        self.setup_guard()
        # The wrapped process makes a real concurrent edit after resolution.
        data=json.dumps(TRUSTED)
        child='printf x >>count; "$1" add ci.release run >/dev/null || exit 9; printf "%s" "$2"'
        self.cli("run","--source",SOURCE,"--","/bin/sh","-c",child,"edit",str(BIN),data,exit=5)
        self.assertEqual((self.root/'count').read_text(),"x")
        self.assertEqual(self.cli("history"),[])

    def test_refuse_ambiguous_mapping_and_type_changes(self):
        self.setup_guard()
        for rows in [
            [dict(job="deploy",message=1)],
            [dict(job="deploy",message="e",note="second")],
            [ROW,dict(job="deploy",message="e")],
            [dict(ROW,message="e")], [],
        ]:
            self.cli(*REPAIR,*APPLY,data={"failures":rows},exit=2)
        self.assertEqual(self.cli("schema","show",SOURCE)["guard"],1)
        self.cli(*REPAIR,"--apply",data=MOVED,exit=2)
        self.cli("transform",SOURCE,"error","upper")
        self.cli(*REPAIR,*APPLY,data=MOVED,exit=5)
        result=self.cli(*REPAIR,"--apply","--guard","1","--expected","2",*AGENT,data=MOVED)
        self.assertEqual(result["profile"]["transform"],{"message":"upper"})
        self.assertIn("DOWN",self.cli(SOURCE,data=MOVED)["output"]["text"])

    def test_guarded_signals_all_rows(self):
        sample={"failures":[dict(ROW,has_more=False,warnings=[],next_cursor=None)]}
        self.setup_guard(sample)
        self.cli(SOURCE,data=sample)
        for extra in [dict(has_more=True),dict(next_cursor="live"),dict(warnings=["partial"])]:
            self.cli(SOURCE,data={"failures":[sample["failures"][0],dict(sample["failures"][0],**extra)]},exit=2)
        self.assertEqual(len(self.cli('history')),1)

    def test_compatible_cost_advice_keeps_rules_unchanged(self):
        rows={"failures":[dict(ROW,job=str(i)) for i in range(20)]}
        self.cli("profile","update",SOURCE,"--rows","/failures","--keep","job,error","--format","compact")
        self.cli("schema","learn",SOURCE,data={"failures":[]},exit=2)
        self.cli("schema","learn",SOURCE,data=rows)
        report=self.cli("schema","diff",SOURCE,data=rows)
        self.assertTrue(report["compatible"])
        self.assertEqual(report["smaller_view"]["format"],"table")
        self.assertGreater(report["smaller_view"]["saved_tokens"],0)
        self.assertEqual(self.cli("profile","show",SOURCE)["profile"]["format"],"compact")
        self.assertEqual(self.cli("history"),[])

    def test_cost_advice_needs_chosen_columns_and_a_real_saving(self):
        rows={"failures":[dict(ROW,job=str(i)) for i in range(20)]}
        # Table is the smallest view of these rows, so no other view saves a
        # token. Without chosen columns, another format could change what the
        # reader gets, so none is advised however much it would save.
        for n,view in enumerate([("--keep","job,error","--format","table"),("--format","compact")]):
            source=f"ci.view{n}"
            self.cli("profile","update",source,"--rows","/failures",*view)
            self.cli("schema","learn",source,data=rows)
            report=self.cli("schema","diff",source,data=rows)
            self.assertTrue(report["compatible"],view)
            self.assertIn("smaller_view",report,view)
            self.assertIsNone(report["smaller_view"],view)

    def test_team_never_uploads_the_guard_or_learns_from_sync(self):
        old=dict(TRUSTED,private_metadata="private-sample-987")
        new=dict(MOVED,private_metadata="private-sample-987")
        with sandbox(BIN) as lab:
            def run(user,*args,data=None,success=True):
                return lab.run(user,*args,data=json.dumps(data).encode() if data else b"",success=success)
            run("alice","profile","update",SOURCE,"--rows","/failures","--keep","job,error","--format","table")
            first=run("alice","schema","learn",SOURCE,data=old)
            failure=run("alice","team","propose",SOURCE,"--measure",*AGENT,data=new,success=False)
            self.assertEqual(failure["error"]["code"],"E_DRIFT")
            run("alice",*REPAIR,*APPLY,data=new)
            result=run("alice","team","propose",SOURCE,"--measure",*AGENT,data=new)
            state=run("riley","team","state")
            for key in ["private_metadata","private-sample-987",first["fingerprint"],"input_schema"]:
                self.assertNotIn(key,json.dumps(state))
            self.assertEqual(len(state["proposals"]),1)
            run("riley","team","approve",str(result["id"]))
            run("bob","team","sync",SOURCE)
            self.assertIsNone(run("bob","resolve","--source",SOURCE)["guard"])
            self.assertEqual(run("bob",SOURCE,data=new)["output"]["text"],run("alice",SOURCE,data=new)["output"]["text"])

    def test_scoping_rules_stateless_and_corrupt_storage(self):
        self.setup_guard()
        self.assertEqual(self.cli('resolve','--source',SOURCE)['guard'],1)
        self.assertIsNone(self.cli('--workspace','other','resolve','--source',SOURCE)['guard'])
        self.cli('--stateless',SOURCE,data=MOVED,exit=2)
        self.cli('--stateless','--source',SOURCE,data=MOVED)
        (self.root/'replace.json').write_text('{"format":"compact"}')
        self.cli("--rules","replace.json",SOURCE,data=MOVED,exit=2)
        self.cli('run','--source',SOURCE,'--','cat',data=MOVED,exit=2)
        self.assertEqual(self.cli("history"),[])
        db=sqlite3.connect(self.root/'data/default.sqlite3')
        with db:
            db.execute("UPDATE schema_guards SET shape='{}'")
        db.close()
        self.cli(SOURCE,data=TRUSTED,exit=1)

    def test_replacement_bounded_history_and_signal_preservation(self):
        self.setup_guard()
        for revision in range(1,11):
            self.cli('schema','learn',SOURCE,'--guard',str(revision),'--expected','1',data=TRUSTED)
        self.assertEqual([r['guard'] for r in self.cli('schema','history',SOURCE)],list(range(11,3,-1)))
        self.cli('schema','rollback',SOURCE,'--guard','11','--expected','1','--to','1',exit=4)
        self.cli('profile','update',SOURCE,'--keep','job')
        self.cli(SOURCE,data=TRUSTED,exit=2)
        self.assertFalse(self.cli('schema','diff',SOURCE,data=TRUSTED)['compatible'])

if __name__=='__main__':
    unittest.main(verbosity=2)
