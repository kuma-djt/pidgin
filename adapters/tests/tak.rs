//! The TAK egress, offline. The live check against a real TAK Server is the `tak` CI job.

mod common;

use pidgin_adapters::tak::{self, Sent, Target};
use pidgin_adapters::{Adapter, by_id, run};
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

/// One CoT event with `detail` as its <detail>, through the TAK egress.
fn cot_with_detail(detail: &str) -> Vec<Sent> {
    let reg = registry();
    let egress = Egress::new("RUR", "RURITANIA", &reg).expect("fixture partner is valid");
    let src = format!(
        "<event version='2.0' uid='U1' type='a-f-G' time='2026-12-16T00:03:00Z' start='2026-12-16T00:03:00Z' \
         stale='2026-12-16T00:08:00Z' how='m-g'><point lat='46' lon='-0.5' hae='15' ce='1' le='1'/>{detail}</event>"
    );
    let cot: &dyn Adapter = by_id("cot").expect("cot adapter");
    tak::unit(cot, src.as_bytes(), &context(), &reg, &egress, TARGET)
}

#[test]
fn the_tag_goes_inside_a_detail_closed_with_white_space() {
    let results = cot_with_detail("<detail><contact callsign='A'/></detail\n >");
    let [Sent::Sent { event, .. }] = results.as_slice() else {
        panic!("one event sent");
    };
    assert_eq!(event.matches("<detail").count(), 1, "{event}");
    assert!(event.contains("<__pidgin "), "{event}");
    assert!(event.ends_with("</__pidgin></detail\n ></event>"), "{event}");
}

#[test]
fn a_source_already_carrying_pidgin_metadata_is_refused() {
    for detail in ["<detail><__pidgin record_id='old'/></detail>", "<detail><a><__pidgin\n/></a></detail>"] {
        let results = cot_with_detail(detail);
        assert!(matches!(results.as_slice(), [Sent::Refused { .. }]), "{detail}: {results:?}");
    }
    assert!(matches!(cot_with_detail("<detail><__pidgin_x/></detail>").as_slice(), [Sent::Sent { .. }]));
}
