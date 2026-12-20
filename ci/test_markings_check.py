"""Tests for ci/markings_check.py, on hand-written tool outputs.

Run from the repository root: python3 -m unittest ci/test_markings_check.py
"""

import json
import os
import subprocess
import sys
import tempfile
import unittest

sys.path.insert(0, os.path.dirname(os.path.abspath(__file__)))
import markings_check  # noqa: E402


def tak(*records, name="a.bin"):
    return json.dumps({"input": name, "records": list(records)})


def sent(marking="<marking scheme='RURITANIA' level='OPEN' rel_to='RUR'/>", rid="r1", time="00:00"):
    return {"event": f"<event time='{time}'><detail><__pidgin record_id='{rid}'>{marking}</__pidgin></detail></event>",
            "record_id": rid, "result": "sent"}


def held(code="rel_to_excludes_partner"):
    return {"reasons": [{"code": code, "detail": "x", "path": "/releasability"}], "record_id": "r1", "result": "held"}


def diff(base, head):
    return markings_check.compare(markings_check.facts(base), markings_check.facts(head))


class Compare(unittest.TestCase):
    def test_a_dropped_rel_to_is_a_difference(self):
        diffs, _ = diff(tak(sent()), tak(sent("<marking scheme='RURITANIA' level='OPEN'/>")))
        self.assertEqual(len(diffs), 1)

    def test_a_new_record_id_or_time_is_not(self):
        self.assertEqual(diff(tak(sent()), tak(sent(rid="r2", time="00:01"))), ([], {}))

    def test_sent_instead_of_held_or_a_new_held_reason_is_a_difference(self):
        self.assertEqual(len(diff(tak(held()), tak(sent()))[0]), 1)
        self.assertEqual(len(diff(tak(held()), tak(held("marking_not_representable")))[0]), 1)

    def test_a_record_only_one_build_sends_is_counted_not_compared(self):
        quarantined = {"reasons": [], "result": "quarantined"}
        self.assertEqual(diff(tak(quarantined), tak(sent())), ([], {"only on this PR": 1}))
        self.assertEqual(diff(tak(sent()), tak(sent(), name="b.bin")), ([], {"only on main": 1, "only on this PR": 1}))

    def test_zmeta_and_envelope_markings_are_read(self):
        def zmeta(level):
            ext = {"vendor.pidgin.record": {"marking": {"scheme": "RURITANIA", "level": level}}}
            return tak({"event": {"payload": {"extensions": ext}}, "result": "sent"})

        self.assertEqual(len(diff(zmeta("OPEN"), zmeta("SEALED"))[0]), 1)
        env = {"input": "e.json", "outcome": "accepted", "envelope": {"releasability": {"level": "OPEN"}}}
        moved = {**env, "envelope": {"releasability": {"level": "OPEN"}, "field_markings": {"/space": {}}}}
        self.assertEqual(len(diff(json.dumps(env), json.dumps(moved))[0]), 1)

    def test_cot_field_markings_and_withheld_fields_are_read(self):
        field = "<marking level='OPEN'/><field_marking pointer='/space/position' level='{}'/>"
        self.assertEqual(len(diff(tak(sent(field.format("OPEN"))), tak(sent(field.format("SEALED"))))[0]), 1)
        record = "<__pidgin record_id='r1' withheld='{}'>"
        moved = sent()
        moved["event"] = moved["event"].replace("<__pidgin record_id='r1'>", record.format("/space/position"))
        self.assertEqual(len(diff(tak(sent()), tak(moved))[0]), 1)

    def test_zmeta_withheld_fields_are_read(self):
        def zmeta(withheld):
            ext = {"vendor.pidgin.record": {"marking": {"level": "OPEN"}, "withheld": withheld}}
            return tak({"event": {"payload": {"extensions": ext}}, "result": "sent"})

        self.assertEqual(len(diff(zmeta(["/space/position"]), zmeta([]))[0]), 1)

    def test_a_field_newly_withheld_by_release_is_a_difference(self):
        def release(withheld):
            held = [{"input": "v.json", "scope": "field", "path": "/space/position", "code": "c"}] if withheld else []
            return json.dumps({"evidence": {"held": held}, "records": [{"input": "v.json", "outcome": "released"}]})

        self.assertEqual(len(diff(release(False), release(True))[0]), 1)



class Adapters(unittest.TestCase):
    def test_an_adapter_new_on_the_pr_is_not_run_on_main(self):
        # main's pidgin-adapt refuses an adapter it does not know, which would stop the whole check.
        cwd = os.getcwd()
        with tempfile.TemporaryDirectory() as repo:
            os.chdir(repo)
            try:
                def commit(adapter):
                    os.makedirs(f"fixtures/adapters/{adapter}/in")
                    open(f"fixtures/adapters/{adapter}/in/x.bin", "w").close()
                    subprocess.run(["git", "add", "."], check=True)
                    subprocess.run(["git", "-c", "user.name=t", "-c", "user.email=t@t", "commit", "-q", "-m", adapter],
                                   check=True)

                subprocess.run(["git", "init", "-q"], check=True)
                commit("ais")
                commit("meshcore")
                self.assertEqual(markings_check.adapters(), ["ais", "meshcore"])
                self.assertEqual(markings_check.adapters("HEAD~1"), ["ais"])
            finally:
                os.chdir(cwd)


if __name__ == "__main__":
    unittest.main()
