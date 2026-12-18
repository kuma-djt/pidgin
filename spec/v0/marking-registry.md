# Marking registry, spec 0.1.0

The registry tells Pidgin which marking schemes exist, how each one orders its levels, and which cross-scheme equivalences someone with authority has signed. Pidgin carries and enforces markings. It does not decide them.

**This repo ships only fictional schemes.** Real scheme tables and real equivalences are configuration a fielding unit loads at runtime. Every scheme in a registry file committed here must carry `"fictional": true`, and CI fails otherwise.

## Format

```json
{
  "registry_version": "0.1.0",
  "schemes": [ Scheme, ... ],
  "equivalences": [ Equivalence, ... ]
}
```

### Scheme

| Key | Type | Rule |
|---|---|---|
| `id` | string | Unique, non-empty. |
| `fictional` | boolean | Required. `true` for anything in this repo. |
| `description` | string | Optional. |
| `levels` | array of strings | At least one, unique, ordered **lowest first**. |
| `dissem_controls` | array of strings | Unique. May be empty. |
| `rel_to_codes` | array of strings | Unique. Country or coalition codes this scheme can release to. May be empty. |

### Equivalence

A versioned, signed table that maps levels and dissemination controls of one scheme to another. It runs one way, `from_scheme` to `to_scheme`; translating back needs its own signed table. A registry holds at most one equivalence for each pair of schemes, so translation never chooses between tables. No entry means no translation: a level or control not listed is held, never guessed.

| Key | Type | Rule |
|---|---|---|
| `id` | string | Unique, non-empty. |
| `version` | integer | 1 or more. |
| `from_scheme`, `to_scheme` | string | Both must be schemes in this registry, and different. |
| `signed_by` | string | Non-empty. Who has authority for this table. |
| `levels` | array | Each entry `{"from": level, "to": level}`, levels of the named schemes. A `from` level appears at most once. |
| `dissem` | array | Optional. Each entry `{"from": control, "to": control}`, controls of the named schemes. A `from` control appears at most once. A control not listed cannot cross. |

## Rules the engine enforces

1. A record's marking is the high-water mark of its fields.
2. Cross-scheme translation uses only a signed equivalence. No entry means no translation.
3. If the target cannot represent a marking, the field is quarantined with a reason. It is never downgraded or dropped silently.
4. REL TO is enforced at egress. A field leaves toward a partner only if that partner is on its list.
5. The rule engine has no default branch. An unmatched marking returns quarantine.

Rule 1 is checked at the boundary when a record is admitted. Rules 2 to 5 are checked at egress; see [releasability.md](releasability.md).

## Example

[examples/registry.fictional.json](examples/registry.fictional.json) defines two made-up schemes, Ruritania and Syldavia, and one signed equivalence between them.
