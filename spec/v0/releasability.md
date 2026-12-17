# Releasability at egress

Admitting a record checks its markings against the registry (see [envelope.md](envelope.md)). Egress decides what of an admitted record may leave toward one partner. Pidgin carries and enforces markings. It does not decide them, and it is not a cross-domain solution.

## Egress

An egress names a **partner**, a REL TO code, and the **target scheme** that partner reads. The target scheme must be in the loaded registry and must list the partner among its REL TO codes. Otherwise the egress is rejected before any record is looked at.

## Rules

Every check is a lookup in the loaded registry. A lookup that finds nothing holds the record or the field. The engine has no default branch.

1. **Same scheme.** If the record's scheme is the target scheme, markings leave as they are.
2. **Cross-scheme.** Otherwise the registry must hold a signed equivalence from the record's scheme to the target scheme. With none, the whole record is held (`equivalence_missing`). Equivalences run one way.
3. **Representable or held.** Each level and each control must have an entry in the equivalence, and each REL TO code must be a code of the target scheme. Anything else is held with `marking_not_representable`. A marking is never downgraded, narrowed or guessed.
4. **REL TO.** A marking releases to the partner only if the partner is on its REL TO list. No list means no partner (`rel_to_excludes_partner`).
5. **Record first.** The record marking is checked first. If it is held, nothing leaves. Because the record marking is the high-water mark of its fields, a field narrower than its record cannot exist, so the raw payload never carries a field to a partner the field excludes.
6. **Fields.** Each field marking is then checked on its own. A held field is removed from the record and its pointer added to `withheld`. A field inside a held field is held with it.
7. **Re-validate.** The record as it would leave, in the target scheme, goes back through the boundary. If it fails (a held field the envelope requires, or a translation that breaks the high-water mark), the whole record is held with `release_invalid`.

## Evidence

`pidgin-release` writes one report per run. It leads with the evidence: every record and field held for releasability, each with its pointer, reason code and plain-words detail, plus the equivalence used (id, version, signer). The released records follow. The report depends only on its inputs, so two runs hash the same.

Only the released envelope crosses to the partner. The reasons stay in the local report.
