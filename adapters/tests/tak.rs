//! The TAK egress, offline. The live check against a real TAK Server is the `tak` CI job.

mod common;

use pidgin_adapters::tak::{self, Sent, Target};
use pidgin_adapters::{by_id, run};
use pidgin_core::Egress;

use common::{adapter_fixtures, context, read, registry};

const TARGET: Target = Target { stale_after_s: 60 };

#[test]
fn every_record_ends_in_exactly_one_result_and_every_event_is_one_well_formed_event() {
    let reg = registry();
    let egress = Egress::new("RUR", "RURITANIA", &reg).expect("fixture partner is valid");
    let mut sent = 0;
    for (id, path, _) in adapter_fixtures() {
        let a = by_id(&id).unwrap_or_else(|| panic!("{path}: no adapter {id:?}"));
        let src = read(&format!("fixtures/{path}"));
        let results = tak::unit(a, &src, &context(), &reg, &egress, TARGET);
        assert_eq!(results.len(), run(a, &src, &context(), &reg).outcomes.len(), "{path}: one result per record");
        assert_eq!(results, tak::unit(a, &src, &context(), &reg, &egress, TARGET), "{path}: deterministic");
        for r in &results {
            let Sent::Sent { record_id, event } = r else { continue };
            sent += 1;
            // A self-closed <detail/> in the source once came out as a second <detail>.
            for (needle, n) in [("<event ", 1), ("</event>", 1), ("<detail", 1), ("</detail>", 1), ("<__pidgin ", 1)] {
                assert_eq!(event.matches(needle).count(), n, "{path}: {needle} in {event}");
            }
            assert!(event.ends_with("</__pidgin></detail></event>"), "{path}: {event}");
            assert!(event.contains(&format!("record_id='{record_id}'")), "{path}: {event}");
        }
    }
    assert!(sent > 0, "no fixture reached TAK");
}

#[test]
fn a_partner_the_marking_does_not_name_gets_nothing() {
    let reg = registry();
    let egress = Egress::new("SYL", "RURITANIA", &reg).expect("SYL is a fictional partner");
    for (id, path, _) in adapter_fixtures() {
        let a = by_id(&id).unwrap_or_else(|| panic!("{path}: no adapter {id:?}"));
        for r in tak::unit(a, &read(&format!("fixtures/{path}")), &context(), &reg, &egress, TARGET) {
            assert!(matches!(r, Sent::Held { .. } | Sent::Quarantined { .. }), "{path}: {r:?}");
        }
    }
}
