# Riak and Solr twin: reference

What the twin answers, how real Riak behaves, and how the twin is built. How to run it is in the README.

| File | Content |
|---|---|
| `docs/riak-probe.sh` | about 100 requests, to run against real Riak |
| `docs/riak-2.2.3-probe.txt` | what Riak KV 2.2.3 / Solr 4.10.4 answered |
| `docs/riak-probe-2.sh`, `docs/riak-2.2.3-probe-2.txt` | a second series: keys, limits, index life cycle |
| `docker/riak/Dockerfile` | builds the single-node reference server |

Principles:

1. A **dev/test stand-in**, single node. Never for production.
2. Sized for about **100 MB per bucket**.
3. **Strict.** A stand-in that accepts more than Riak hides bugs until deployment. Where real Riak rejects, the twin rejects with the same status. Where a request uses something the twin does not implement, it answers 400 and logs the request.
4. **No name is built in.** It serves the buckets, indexes and schemas it is given. Those of the tests and examples (a chain of bike workshops) are made up.
5. Out of scope: replication, anti-entropy, siblings, protocol buffers, bucket types, MapReduce, secondary indexes, CRDT data types other than legacy counters, security.

## 1. Supported requests

### 1.1 Key-value, port 8098

| Operation | Request | Answer |
|---|---|---|
| Get | `GET /riak/{bucket}/{key}` | 200 with `X-Riak-Vclock`, `Content-Type` as stored, body; or 404 `not found` |
| Put | `PUT /riak/{bucket}/{key}?returnbody=true`, optional `X-Riak-Vclock` | 200 with the new `X-Riak-Vclock` and the body; 204 without `returnbody` |
| Delete | `DELETE /riak/{bucket}/{key}`, optional `X-Riak-Vclock` | 204, or 404 if absent |
| List keys | `GET /buckets/{bucket}/keys?keys=stream` | 200 chunked: concatenated `{"keys":[...]}` objects, some of them empty |
| Set props | `PUT /buckets/{bucket}/props` with `{"props":{name: value}}` | 204; 400 if `search_index` names an unknown index |
| Reset props | `DELETE /buckets/{bucket}/props` | 204 |
| Add to counter | `POST /buckets/{bucket}/counters/{name}?returnvalue=true`, body is a signed integer | 200 with the new value as text; 204 without `returnvalue`; 409 if the bucket lacks `allow_mult=true`; 400 on a bad body |
| Read counter | `GET /buckets/{bucket}/counters/{name}` | 200 with the value as text, or 404 |
| Health | `GET /ping` | 200 `OK` |
| Cluster info | `GET /stats` | JSON with `ring_members`, `connected_nodes`, versions; `storage_backend` is `riak_twin`, which tells the twin from a real node |

### 1.2 Search administration

| Operation | Request | Answer |
|---|---|---|
| Create schema | `PUT /search/schema/{name}`, XML body | 204 |
| Create index | `PUT /search/index/{name}` with `{"schema": name}` | 204 |
| Read index | `GET /search/index/{name}` | 200 `{"name":…,"n_val":3,"schema":…}`, or 404 |
| Delete index | `DELETE /search/index/{name}` | 204, also when absent; 409 while a bucket still uses it |
| Fields of an object | `PUT /search/extract`, the object as body | 200 with its fields as JSON; stores nothing |
| List cores | `GET :8093/internal_solr/admin/cores?wt=json&indexInfo=false` | JSON with one entry per index under `status` |

### 1.3 Search

`GET /search/query/{index}` on port 8098:

| Parameter | Values |
|---|---|
| `q` | see 1.5; spaces arrive as `+` |
| `wt` | `json` |
| `rows`, `start` | Solr's default for `rows` is 10 |
| `sort` | `field asc\|desc` keys, separated by commas |
| `fl` | comma-separated field names |
| `cursorMark` | `*`, then the previous `nextCursorMark` |
| `group`, `group.field`, `group.main` | |
| `facet`, `facet.field` (repeatable), `facet.mincount`, `facet.limit`, `facet.sort` | |
| `facet.pivot`, `facet.pivot.mincount` | |

### 1.4 Schemas

Solr 1.5 schemas, with:

- the Riak fields `_yz_id`, `_yz_rk` (key), `_yz_rt` (bucket type), `_yz_rb` (bucket), and others that are indexed but not returned;
- declared fields, and dynamic ones such as `*_dt`. A field with no `stored` attribute is stored;
- the types `string` (exact, case-sensitive, not split into words), `int`, `date`, `boolean`, and `ignored`. With a last `*` of type `ignored`, every other field is dropped, so an index holds only part of each object.

`crates/twin-index/tests/fixtures` has examples.

### 1.5 Queries

| Form | Example |
|---|---|
| Everything | `*:*` |
| Field, and grouped values | `repair_stage:(a OR b)` |
| Negation | `-repair_stage:(a OR b)`, `AND NOT f:v`, `AND !(f:v AND g:w)` |
| Missing field | `(*:* -f:*)`, `-f:[* TO *]` |
| Wildcards, also leading | `_yz_rk:*abc*`, `f:*`, `f:(*)` |
| Ranges | `changed_dt:[a TO b]`, `[a TO *]` |
| Date math | `[* TO NOW]`, `[* TO NOW-7DAY]` |
| Quoted values | `f:"a b"`, `f:""` |
| Escapes, also inside wildcards and ranges | `*ab\-c*`, `[2026\-01\-02T00:00:00Z TO *]` |

## 2. Behaviour of real Riak

All of this was measured on Riak KV 2.2.3 / Solr 4.10.4, and the twin does the same unless said otherwise. Most of the evidence is in `riak-2.2.3-probe.txt` and `riak-2.2.3-probe-2.txt`. These are the points most likely to be got wrong.

**Queries**

1. **`AND` and `OR` have no precedence.** `a OR b AND c` returns only documents matching `b` and `c`; so does `b AND c OR a`. This is Lucene's classic parser: each clause is required, optional or forbidden. `AND` makes the clauses on both sides required (unless forbidden), `OR` and a plain space leave them optional. If a group has a required clause, optional ones do not filter; otherwise at least one must match. So the parser is not a precedence-based one.
2. **A group with only negations matches nothing**, unless it is the whole query. `-repair_stage:x` alone works; `detail_depot_id:100 AND (-repair_stage:x)` returns 0.
3. `a OR -b` means "`a` and not `b`", by the same rule.
4. An unknown field in `q` gives 0 results with status 200 (the catch-all accepts any name). The twin also logs a warning. An unknown field in `sort` gives 400.
5. Ranges need full dates: `[2026-01-02 TO *]` is a 400. Fractions such as `23:00:00.00000Z` are accepted. `to` in lower case is a 400.
6. An empty `q` returns 0 results with status 200. A syntax error is a 400.
7. An empty string counts as a present field.

**Sorting, paging, cursors**

8. Documents without the sort field come last, in both directions.
9. Strings sort by byte value: `K5` comes before `k1` in ascending order.
10. `cursorMark` requires `_yz_id` in the sort and `start` absent or 0, otherwise 400. At the end, the answer has no documents and returns the same mark it was given.
11. Riak's marks may hold characters that must be escaped in a URL. The twin's marks are made only of URL-safe characters, so a client that forgets to escape them works on the twin and may fail on Riak.

**Facets and grouping**

12. `facet.sort` accepts any text, such as `_yz_rk desc`. Any value other than a count order means "by value".
13. With no `facet.sort`, values are ordered by count, except with `facet.limit=-1`, where they are ordered by value.
14. `facet.mincount=0` lists values that occur in the index but in no matching document, with count 0.
15. `facet_fields` is a flat list: `["r1",2,"r2",1]`.
16. With `group.main=true`, `numFound` counts matching documents, not groups; `start` and `rows` count groups; each group gives its first document in sort order.
17. Parameters without a value, and empty ones (`&&`), are ignored, and so is `_` (a usual cache buster). The twin lets these through.

**Indexing**

18. **One bad value drops the whole document from the index**, while the put succeeds: an unparsable date, or two values in a single-valued field. The twin does the same and logs it.
19. For dynamic fields the longest pattern wins, whatever the order: `detail_step_log_*` beats `*_id`. Declared fields come first.
20. A write became visible in search after about 0.9 s.
21. The stock extractor joins nested JSON keys with `.`, and for Erlang values indexes only the `_yz_*` fields.

**Key-value**

22. A put with an outdated `X-Riak-Vclock` is accepted and wins. An undecodable one is a 500.
23. A put whose body is not a valid Erlang term, with content type `application/x-erlang-binary`, is a 500.
24. Keys may contain spaces, `/` and `;` when URL-escaped.

**Index life cycle**

25. Setting `search_index` on a bucket that already holds objects indexes none of them, and an index deleted then created again comes back empty. Only later puts are indexed.
26. A schema uploaded again while its index exists is accepted (204) and has no effect on that index.
27. `PUT /search/index` blocks 4 to 10 s on Riak, then the index is usable. The twin answers at once.
28. Riak checks a schema on upload (400: bad XML, missing or altered `_yz_*` fields, `version` other than 1.5). What only Solr detects, such as an unknown type, gives 204 on the schema and 400 on the index.

**Limits**

29. A request line over 8192 bytes is a 400 with an empty body: about 8170 bytes of path and query.
30. More than 1024 clauses in one group is a 400 `too many boolean clauses`.

**More on queries**

31. There is no default field: a term without a field is a 400. This includes lower-case `and`, `or`, `not`, and `- type:a` with a space after the operator.
32. Dates are read leniently: `2026-02-29` is March 1st, month 13 rolls over. Date math units are case-sensitive and `WEEK` does not exist.
33. A bad int is a 400 as a term and a 500 as a range bound.
34. Booleans: `1`, `t` and `True` are true, anything else is false.
35. A known parameter with an empty value is an error (`rows=` is a 500); point 17 holds only for unknown names. `wt` other than `json` returns XML on Riak and a 400 on the twin.
36. `;` separates parameters, like `&`.
37. Documents without the group field form one group, with the value `null`.

**More on objects**

38. In a key, `+` and `%20` are a space, `%2B` is `+`, `%2F` is `/`. `a+b` and `a%20b` are the same object.
39. A deleted key stays in listings for about 3 s while a get already answers 404.

The tests of this repo hold many more cases, all with expected values recorded from Riak.

## 3. Design

```
                 8098                                    8093
   /riak  /buckets  /search  /stats  /ping        /internal_solr/admin/cores
                     |                                     |
                 axum + tokio -----------------------------+
                     |
     +---------------+----------------+
     |                                |
 object store                     indexes (one table per Riak index)
 redb file, or memory             documents = typed fields kept by the schema
     |                                ^
     +--- put / delete ---> extractor -> schema -> applied after --index-delay
```

| Concern | Choice |
|---|---|
| HTTP | `axum` on `tokio`, two listeners |
| Store | `redb`; a memory-only implementation behind the same trait |
| Erlang terms | `eetf`, for extraction only. The stored bytes are returned untouched. |
| Schema XML | `quick-xml` |
| Query parser | hand-written, producing groups of required/optional/forbidden clauses |
| Evaluation | scan of the table on one thread, fast enough at the target size (section 4) |

- `X-Riak-Vclock`: a per-key version number, base64-encoded. Opaque to the client.
- Indexes are never saved: they are rebuilt from the store at start.
- `numFound` and facets need the full match set anyway, so a scan loses little. Only the rows needed are sorted.
- Each query is compiled once (field lookups, wildcard matchers, parsed dates), then run on every document.

Options:

| Option | Default | Purpose |
|---|---|---|
| `--data-dir PATH` | `./data` | where the `redb` file lives |
| `--ephemeral` | off | keep everything in memory |
| `--index-delay MS` | 1000 | imitate Riak's lag, so code that forgets to wait fails locally too |
| `--erlang-fields flat\|none` | `flat` | fields of objects stored as Erlang terms |
| `--erlang-null ATOMS` | `nil` | atoms that mean "no value" in those terms, separated by commas |
| `--http`, `--solr` | `127.0.0.1:8098`, `127.0.0.1:8093` | listeners |
| `POST /_twin/reset` | | empties the store between test runs |

## 4. Checks

`twin-compare` sends the same data and the same requests to the twin and to real Riak 2.2.3, then compares ids, order, `numFound`, facet counts and status. The README explains how to run it.

- **JSON objects:** 50 000 generated queries over 5 seeds and 3 sets of documents, 608 queries in the forms of 1.5, and the 219 requests of the probe scripts: no unexplained difference. About 11 % of the generated queries are compared on counts only, because their sort leaves ties on a partial page.
- **Erlang terms**, with the twin's rules loaded in the test Riak: 10 000 generated queries, the 608 others, and the fields of 10 000 generated terms: no difference. This checks the twin against Riak and Solr, not the rules against those of another extractor.
- **Speed over HTTP**, release build, 100 000 documents in one index: match all 42 ms, four-key sort 24 ms, leading wildcard 37 ms, `rows=100000` 243 ms, `group.main` with a facet 201 ms, full cursor walk 0.5 s. 570 MB of memory. Restart after `kill -9`: 2 s. Writes during a cursor walk make each page scan the index again.

**Accepted differences:** index creation is instant; error texts are shorter; the partition in `_yz_id` is constant; unsorted results come in another order; with `facet.mincount=0` Riak may also list values left by deleted documents. A cursor walk sorted on the same date field twice, in opposite directions, loses documents on Riak (a Solr bug) and not on the twin.

**Not implemented, answered by a 400** that starts with `not implemented by the twin`: regular expressions, fuzzy and proximity search, local parameters, wildcards on int and date fields (Riak answers 200, but matches its internal number encoding), XML output, siblings, secondary indexes.

When in doubt, compare with real Riak rather than trusting memory of Solr: add the case to `riak-probe.sh`, run it, record the answer.

## 5. Erlang terms

Stock Riak indexes only the key of an `application/x-erlang-binary` object. A cluster that searches such objects runs a custom extractor, whose rules are its own. Those of the twin are at the top of `crates/twin-index/src/erlang.rs`.

Two facts about Riak that matter when comparing with a cluster:

- It decodes such an object when it stores it: during indexing an extractor receives the **term**, not the bytes.
- `PUT /search/extract` runs an extractor and stores nothing, but passes the **bytes**. An extractor that only accepts terms fails there.

Ways to learn the rules of a cluster, best first: the source of its extractor; its `.beam` file from a node; `PUT /search/extract`; comparing stored objects with `q=*:*&fl=*`.
