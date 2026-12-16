# riak_twin

A dev/test stand-in for Riak KV 2.2.3 with Riak Search (Solr 4.10.4), for applications that use the HTTP interface. Not for production.

The supported requests, the measured behaviour of real Riak and the design are in `docs/design.md`.

## Run

``` bash
export CARGO_TARGET_DIR=/dev/shm/riak_twin/target   # keeps build output off the disk
cargo run --release -p riak-twin -- --ephemeral
```

It listens on 127.0.0.1:8098 (Riak) and 127.0.0.1:8093 (Solr). Without `--ephemeral` the data is kept in `./data`. `--help` lists the options. `POST /_twin/reset` empties it.

Or in a container, with the data in a volume (the image is 11 MB): see the top of `Dockerfile`.

## Use it from an application

Point the application's Riak endpoint to `http://127.0.0.1:8098`. A new twin is empty: create the schemas, the indexes and the bucket properties as on a new cluster.

``` bash
R=http://127.0.0.1:8098
curl -X PUT $R/search/schema/depots -H 'Content-Type: application/xml' --data-binary @crates/twin-index/tests/fixtures/depots.xml
curl -X PUT $R/search/index/depots -H 'Content-Type: application/json' -d '{"schema":"depots"}'
curl -X PUT $R/buckets/depots/props -H 'Content-Type: application/json' -d '{"props":{"search_index":"depots"}}'
```

Counters need a bucket with `{"props":{"allow_mult":true}}`.

A script that sets up or empties buckets can make sure it does not talk to a real cluster: only the twin has `"storage_backend":"riak_twin"` in `GET /stats`.

## Limits

**The fields of Erlang terms depend on the cluster.** Stock Riak does not index objects stored as `application/x-erlang-binary`; a cluster that searches them runs a custom extractor. The twin has rules of its own: it joins nested keys with `_`, so `detail.depot.id` is searched as `detail_depot_id`. They are listed at the top of `crates/twin-index/src/erlang.rs`. If your extractor has other rules, a search that works on the twin may behave differently on the cluster.

Atoms that mean "no value" are not indexed. The default is `nil`; `--erlang-null nil,undefined` sets others.

Indexes are rebuilt at start, so a change of rules applies to the stored objects after a restart. `--erlang-fields none` gives the behaviour of stock Riak, where only the key is searchable.

To see the fields of an object without storing it: `PUT /search/extract`, with its content type. Real Riak has the same request.

A request the twin does not support gets a 400 and a warning in the log, never a guess.

## Crates

| Crate | Role |
|---|---|
| `riak-twin` | server, HTTP routes, delayed indexing |
| `twin-store` | objects, props, counters, schemas, in memory or in a `redb` file |
| `twin-index` | schema XML, field extraction, document table |
| `twin-query` | Solr query language |
| `twin-search` | sorting, cursors, facets, grouping, response |
| `twin-model` | shared types |
| `twin-compare` | sends the same requests to real Riak and to the twin, reports differences |

## Compare with real Riak

``` bash
docker build -t riak-kv:2.2.3 docker/riak
docker run -d --name riak-ref -p 127.0.0.1:18098:8098 -p 127.0.0.1:18093:8093 riak-kv:2.2.3
cargo run --release -p riak-twin -- --ephemeral --erlang-fields none --http 127.0.0.1:28098 --solr 127.0.0.1:28093
cargo run --release -p twin-compare -- run --reference http://127.0.0.1:18098 \
    --candidate http://127.0.0.1:28098 --cand-solr http://127.0.0.1:28093 --seed 1 --queries 10000
```

For Erlang terms, give the test Riak the twin's rules, start the twin without `--erlang-fields none`, and store the documents as terms:

``` bash
docker cp crates/twin-compare/erlang/. riak-ref:/tmp/erlang
docker exec riak-ref bash /tmp/erlang/install.sh
cargo run --release -p twin-compare -- run ... --format erlang --parts corpus,generated,extract
```

## Compare the Erlang rules with those of a cluster

`--parts extract` sends generated terms to `PUT /search/extract` on both sides and lists the fields that differ. It stores nothing:

``` bash
cargo run --release -p twin-compare -- run --reference http://<node>:8098 \
    --candidate http://127.0.0.1:8098 --parts extract --queries 200
```

If the reference answers 500 to everything, its extractor probably accepts only decoded terms: Riak decodes an Erlang object when it stores it, but this request passes the bytes. The rules then have to come from its source, or from comparing stored objects with their indexed fields.
