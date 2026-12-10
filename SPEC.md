# CAISON — specification

**Crush AI-native Semantic Object Notation** — a human-readable configuration and
serialization format that blends JSON structure with AI-native primitives:
confidence weights, semantic keys, annotations, and synthesized values.

- **Format version:** `1.0` (the `@caison { version: "1.0" }` default)
- **Status:** draft — grammar stable, conformance corpus growing
- **License:** spec + reference implementation MIT OR Apache-2.0
- **File extension:** `.caison` (formerly CSON / `.cson`; renamed 2026-09-27 to avoid
  CoffeeScript Object Notation, which owns the `cson` name and `.cson` extension)

This document is **language-agnostic**. It defines the format; a *parser* is an
implementation of it. The Rust reference parser lives in this repository
(`src/`); other languages are expected to ship their own (`caison-py`, …).

---

## 1. Design goals

1. **JSON-compatible shape, AI-native values.** A CAISON document is an object of
   key/value nodes, like JSON — plus four primitives JSON lacks.
2. **Human-editable.** Comments, optional trailing commas, bare keys, and
   whitespace-insensitive structure.
3. **Lossless to JSON.** Every CAISON node has a defined JSON projection
   (§6), so a CAISON document can be consumed by any JSON tooling.
4. **Confidence is first-class.** A value may carry a probability, because an
   agent-generated document should be able to say *how sure it is*.

The four primitives, and what each is for:

| Primitive | Syntax | Purpose |
|---|---|---|
| **Semantic key** | `~"intent text": value` | A fuzzy-match anchor — the key means *this intent*, not an exact string |
| **Confidence** | `value ~0.95` | How sure the producer is of this node |
| **Annotation** | `@name(args) { k: v }` | Metadata attached to a node or document (provenance, status, rationale) |
| **Synthesized value** | `@synthesize("description")` | A placeholder: the value is to be *generated* to satisfy the description |

---

## 2. Lexical structure

### 2.1 Whitespace and comments

Whitespace is insignificant except inside strings. Comments run from `#` to end
of line and may appear anywhere whitespace may.

```
# a whole-line comment
key: "value"   # a trailing comment
```

### 2.2 Keys

A key is one of:

- **Bare key** — a run of characters up to the first `:`, whitespace-trimmed.
  `name: "x"`, `a-key: 1`
- **Quoted key** — a double-quoted string. `"two words": 1`
- **Semantic key** — `~` immediately followed by a double-quoted string.
  `~"billing or refund issues": handler` (see §4.1)

A key must be followed by `:`. A bare key may not begin with `{`, `}`, `[`,
`]` or `@`; at those characters a parser must report an error rather than read a
key (§7).

A document is a sequence of `key: value` pairs, not a braced object: a top-level
`{ "a": 1 }` is an error. (Whether a braced top-level JSON object should also be
accepted is an open question; until it is settled, parsers reject it.)

### 2.3 Values

A value is one of:

| Form | Example |
|---|---|
| String | `"hello"` |
| Number | `42`, `3.14` (all numbers are IEEE-754 doubles) |
| Boolean | `true`, `false` |
| Null | `null` |
| Object | `{ a: 1, b: 2 }` |
| Array | `[1, 2, 3]` |
| Synthesized | `@synthesize("a complimentary color")` |

**String escapes** are exactly JSON's:

| Escape | Meaning |
|---|---|
| `\"` | quotation mark |
| `\\` | backslash |
| `\/` | solidus |
| `\b` `\f` `\n` `\r` `\t` | backspace, form feed, line feed, carriage return, tab |
| `\uXXXX` | the UTF-16 code unit `XXXX` (four hex digits, either case) |

A character outside the Basic Multilingual Plane is written as a UTF-16 surrogate
pair of two `\u` escapes: `\ud83d\ude00` is 😀. A parser must reject, with
a positional message, any other escape (such as `\q`), a `\u` without four hex
digits, and a lone surrogate (a high surrogate not followed by a low one, or a
low surrogate on its own). It must never keep the escape's characters as literal
text.

### 2.4 Sections

A bare `[name]` on its own line opens a **section** (`name` is defined in §5:
letters, digits, `_`, `-` and `.`, so `[1, 2]` is an error, not a section): all following key/value
pairs until the next section belong to a nested object under `name`. Sections
are sugar for nesting — `[a]` + `x: 1` ⇔ `a: { x: 1 }`.

### 2.5 Document version

`@caison { version: "1.0" }` (or `@caison("1.0")`) sets the document's version.
Absent, the version is `1.0`.

`@cson` is the pre-rename spelling of this directive. Parsers MUST read it exactly
like `@caison` (so documents written before the rename keep their meaning);
printers MUST write `@caison`. The alias is deprecated.

---

## 3. Node model

A **node** is a value plus optional metadata:

```
node      := value (confidence | annotation)*
value     := string | number | boolean | null | object | array | synthesize
confidence:= "~" number          # 0.0 … 1.0, at most once per node
annotation:= "@" name ( "(" args ")" )? ( "{" props "}" )?
```

**Metadata order is free.** `v ~0.9 @wip` and `v @wip ~0.9` are the same node.
Confidence and annotations are both node metadata and ordering them carries no
meaning, so a parser must accept either. A node may carry **at most one**
confidence; a second is an error.

This is the unit of the format: unlike JSON, a *value* and its metadata travel
together. A parser produces a tree of nodes rooted in a document object.

**Duplicate keys are an error** (same as JSON). A parser must reject them.

---

## 4. The primitives

### 4.1 Semantic keys

```caison
~"billing or refund issues": "route to support"
```

A semantic key carries **intent**, not an exact name. The key's meaning is the
described intent; a consumer that fuzzy-matches keys (an LLM, an embedding
index) uses the text. An exact-match consumer treats the text as the key.

### 4.2 Confidence

```caison
temperature: 21.5 ~0.8
```

A confidence of `0.8` on a value means "the producer believes this is right
with probability ≈0.8". Range is `[0.0, 1.0]`; absent means *unstated* (which is
**not** the same as `1.0` — it is "no claim"). Parsers must preserve the
distinction between absent and `1.0`.

### 4.3 Annotations

```caison
port: 8080 @wip { owner: "foreman" }
host: "localhost" @temporary
model: "x" @caison("1.5")        # args form
```

An annotation has a name, optional parenthesized **args** (a raw string), and
optional `{ key: value }` **properties** (string values). Multiple annotations
may stack. `@caison` is reserved for document metadata (§2.5).

Annotations attach to the **next node** in a document (a pending annotation is
applied to the following key/value pair), or to a value inline.

### 4.4 Synthesized values

```caison
accent: @synthesize("a complimentary color to #3366cc")
```

A **synthesized value** is an instruction, not data: the value should be
generated to satisfy the description. A consumer that cannot synthesize must
surface it as *unresolved*, never as a literal string (see §6).

---

## 5. Grammar (EBNF)

```ebnf
document     = { annotation | section | pair | comment } ;
section      = "[" ws name ws "]" ;
name         = name_char { name_char } ;
name_char    = letter | digit | "_" | "-" | "." ;   (* letter/digit: Unicode alphabetic/numeric *)
pair         = key ws ":" ws node ;
key          = semantic_key | quoted_key | bare_key ;
semantic_key = "~" ws quoted_string ;
quoted_key   = quoted_string ;
bare_key     = bare_start { ? any char except ':' and newline ? } ;
bare_start   = ? any char except ':', newline, '{', '}', '[', ']', '@', '~', '"' ? ;
quoted_string= '"' { ? any char except '"' and '\' ? | escape } '"' ;
escape       = "\" ( '"' | "\" | "/" | "b" | "f" | "n" | "r" | "t" | "u" hex hex hex hex ) ;

node         = value { ws ( "~" ws number | annotation ) } ;   (* order is free; at most one confidence *)
value        = string | number | boolean | null | object | array | synthesize ;
object       = "{" ws [ pair { ws "," ws pair } [ ws "," ] ws ] "}" ;
array        = "[" ws [ node { ws "," ws node } [ ws "," ] ws ] "]" ;
synthesize   = "@synthesize" ws "(" ws quoted_string ws ")" ;

annotation   = "@" ident [ ws "(" args ")" ] [ ws "{" ws props ws "}" ] ;
ident        = { letter | digit | "_" } ;
props        = prop { ws "," ws prop } [ ws "," ] ;
prop         = name ws ":" ws string ;
```

Trailing commas are permitted in objects, arrays, and annotation properties.
Comments (`# … EOL`) may appear anywhere whitespace is allowed.

---

## 6. JSON projection

Every CAISON document maps to JSON so existing tooling can consume it.

**The rule is one sentence:** a node with no metadata projects to its bare value;
a node carrying confidence or annotations projects to a **wrapper object**.

```json
{ "$value": <the projected value>,
  "$confidence": 0.95,                     // omitted when unstated
  "$annotations": [ { "name": …, "args": …, "properties": {…} } ] }   // omitted when empty
```

- **Value** → its JSON equivalent. Objects recurse; arrays recurse.
- **Semantic key** → the key's text, verbatim (the `~` is syntax, not data).
- **Synthesized value** → `{ "$synthesize": "the description" }`.
- **Keys beginning with `$` are reserved** at the top level of a projected object.
  A CAISON document must not use them as bare keys; a parser projecting one is an error.

```caison
name: "avalanche"                  # no metadata
temperature: 21.5 ~0.8
tags: [1 ~0.5, 2]
port: 8080 @wip { owner: "foreman" }
```

```json
{
  "name": "avalanche",
  "temperature": { "$value": 21.5, "$confidence": 0.8 },
  "tags": [ { "$value": 1.0, "$confidence": 0.5 }, 2.0 ],
  "port": { "$value": 8080.0,
            "$annotations": [ { "name": "wip", "args": null,
                                "properties": { "owner": "foreman" } } ] }
}
```

Because the wrapper is keyed on the node rather than on its parent's key, it
applies **identically to object values and array elements** — an array element is
a node (§5) and may carry metadata like any other.

The projection is **lossless in meaning**: `$confidence` is present only when
stated, so an absent confidence and an explicit `~1.0` remain distinguishable in
the projection, as §4.2 requires. A document can therefore be reconstructed from
its projection plus the CAISON printer (syntax — comments, section sugar, key order
— is not preserved).

> **Why a wrapper and not sibling keys.** An earlier draft specified
> `"<key>$confidence"` siblings. That form cannot express metadata on an array
> element (there is no key to hang a sibling from), and a document containing a
> literal `t$confidence` key collides with the projection of `t: … ~…`. The
> wrapper has neither problem and matches the precedent `$synthesize` already
> sets: a distinguishing object, never a bare value.

## 7. Errors

A conforming parser must reject, with a positional message:

- an unclosed object, array, annotation, section, or string;
- a top-level braced object (`{ … }` in place of `key: value` pairs);
- input left over at the top level that is not a pair, section or annotation
  (such as a stray `}` or `]`);
- a section name that is empty or contains a character outside `name` (§5);
- a string escape outside §2.3, a `\u` escape without four hex digits, or a lone
  surrogate;
- a duplicate key;
- a confidence outside `[0.0, 1.0]`;
- more than one confidence on a single node;
- a key with no following `:`;
- a malformed annotation property.

---

## 8. Conformance

An implementation is *conforming* if it passes every vector in
[`conformance/`](conformance/). The corpus is language-neutral: each vector is an
input document plus its expected parse result (or expected error). Run it from
any language.

Adding a primitive or changing the grammar is a **spec change**: bump the format
version, add vectors, and update every parser. Parsers must not diverge from the
corpus.

---

## 9. Versioning

The format version is the string in `@caison { version: … }`. `1.0` is the current
draft. A change that alters the meaning of an existing document is a breaking
change and requires a new major version; additive primitives may bump the minor
version. A parser must surface the document's declared version to its caller.
