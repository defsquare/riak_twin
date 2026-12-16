#!/bin/bash
# Second probe: key escaping, index life cycle, schema replacement, URL length, and the
# usual steps to set up an index, with their timings.
# The expected output is in riak-2.2.3-probe-2.txt. Unlike riak-probe.sh it runs from the host:
#
#   bash docs/riak-probe-2.sh http://127.0.0.1:18098 http://127.0.0.1:18093
#
# Arguments: Riak HTTP base URL (default http://127.0.0.1:8098), Solr base URL (default: same
# host, port 8093). It only uses names starting with cmp_p2_ and deletes its indexes at the end.
# Timings are wall-clock milliseconds from the request named on the same line.
R=${1:-http://127.0.0.1:8098}
S=${2:-$(echo "$R" | sed -E 's/:[0-9]+$/:8093/')}
SLEEP_RESET=${SLEEP_RESET:-10} # seconds to wait after resetting the props
req() { # label, curl args...
  local label=$1; shift
  echo "## $label"
  curl -s -g -w '\n[%{http_code} %{content_type}]\n' "$@" \
    | sed -E 's/^\{"responseHeader".*"[(]?_yz_pn:[^"]*".*\}\},"(response|grouped|error)"/{"\1"/' | cut -c1-1800
}
code() { curl -s -g -o /dev/null -w '%{http_code}' "$@"; }
now() { date +%s%3N; }
in_cores() { curl -s "$S/internal_solr/admin/cores?wt=json&indexInfo=false&_=$(now)" | grep -q "\"$1\":{"; }
core_field() { # index, field: value of the field in the core's status entry
  curl -s "$S/internal_solr/admin/cores?wt=json&indexInfo=false" | grep -o "\"$1\":{[^}]*}" | grep -o "\"$2\":\"[^\"]*\""
}
found() { # index, query: numFound
  curl -s -g "$R/search/query/$1?wt=json&rows=0&q=$2" | sed -E 's/.*"numFound":([0-9]+).*/\1/'
}
wait_found() { # index, query, expected, max seconds: poll every 100 ms
  local t0; t0=$(now)
  for _ in $(seq 1 $(($4 * 10))); do
    [ "$(found "$1" "$2")" = "$3" ] && { echo "  numFound($2)=$3 after $(($(now) - t0)) ms"; return; }
    sleep 0.1
  done
  echo "  numFound($2) still $(found "$1" "$2") after $4 s, expected $3"
}
jput() { # bucket, key, json
  curl -s -o /dev/null -w "put $1/$2 %{http_code}\n" -XPUT "$R/riak/$1/$2" -H 'Content-Type: application/json' -d "$3"
}
schema() { # name, extra field lines
  cat <<XML
<?xml version="1.0" encoding="UTF-8" ?>
<schema name="$1" version="1.5">
<fields>
$2
  <field name="_yz_id"   type="_yz_str" indexed="true" stored="true"  multiValued="false" required="true"/>
  <field name="_yz_ed"   type="_yz_str" indexed="true" stored="false" multiValued="false"/>
  <field name="_yz_pn"   type="_yz_str" indexed="true" stored="false" multiValued="false"/>
  <field name="_yz_fpn"  type="_yz_str" indexed="true" stored="false" multiValued="false"/>
  <field name="_yz_vtag" type="_yz_str" indexed="true" stored="false" multiValued="false"/>
  <field name="_yz_rk"   type="_yz_str" indexed="true" stored="true"  multiValued="false"/>
  <field name="_yz_rt"   type="_yz_str" indexed="true" stored="true"  multiValued="false"/>
  <field name="_yz_rb"   type="_yz_str" indexed="true" stored="true"  multiValued="false"/>
  <field name="_yz_err"  type="_yz_str" indexed="true" stored="false" multiValued="false"/>
  <dynamicField name="*_dt"  type="date" indexed="true" stored="true"/>
  <dynamicField name="*" type="ignored"/>
</fields>
<uniqueKey>_yz_id</uniqueKey>
<types>
  <fieldType name="string" class="solr.StrField" sortMissingLast="true"/>
  <fieldType name="date" class="solr.TrieDateField" sortMissingLast="true"/>
  <fieldType name="_yz_str" class="solr.StrField" sortMissingLast="true"/>
  <fieldtype name="ignored" stored="false" indexed="false" multiValued="true" class="solr.StrField"/>
</types>
</schema>
XML
}
V1='<field name="repair_stage" type="string" multiValued="false" indexed="true" />
<field name="color" type="string" multiValued="false" indexed="true" />'
V2='<field name="repair_stage" type="string" multiValued="false" indexed="true" />
<field name="size" type="string" multiValued="false" indexed="true" />'
put_schema() { # name, fields
  schema "$1" "$2" | curl -s -o /dev/null -w "put schema $1 %{http_code}\n" -XPUT "$R/search/schema/$1" -H 'Content-Type: application/xml' --data-binary @-
}
put_index() { # index, schema: prints status and duration of the request
  local t0 c; t0=$(now)
  c=$(code -XPUT "$R/search/index/$1" -H 'Content-Type: application/json' -d "{\"schema\":\"$2\"}")
  echo "put index $1 $c in $(($(now) - t0)) ms"
}
wait_index() { # index: time until GET /search/index answers 200 and until the core is listed
  local t0 g="" c=""; t0=$(now)
  for _ in $(seq 1 600); do
    [ -z "$g" ] && [ "$(code "$R/search/index/$1")" = 200 ] && g=$(($(now) - t0))
    [ -z "$c" ] && in_cores "$1" && c=$(($(now) - t0))
    [ -n "$g" ] && [ -n "$c" ] && break
    sleep 0.1
  done
  echo "  GET index 200 after ${g:-never} ms, listed in cores after ${c:-never} ms"
}
wait_gone() { # index: time until the core leaves the list
  local t0; t0=$(now)
  for _ in $(seq 1 600); do in_cores "$1" || { echo "  gone from cores after $(($(now) - t0)) ms"; return; }; sleep 0.1; done
  echo "  still in cores after 60 s"
}
props() { # bucket, json props
  curl -s -w " [%{http_code}]\n" -XPUT "$R/buckets/$1/props" -H 'Content-Type: application/json' -d "{\"props\":$2}"
}

echo "# KEYS"
B=cmp_p2_keys
for k in 'a+b' 'a%20b' 'a%2Bb' 'a%2bb' 'a%2Fb' 'a/b' 'a%3Bb' 'a;b' 'a%25b' 'a*b'; do
  curl -s -g -o /dev/null -w "put $k %{http_code}\n" -XPUT "$R/riak/$B/$k" -H 'Content-Type: text/plain' --data-binary "sent as $k"
done
for k in 'a+b' 'a%20b' 'a%2Bb' 'a%2Fb' 'a/b' 'a;b' 'a%25b' 'a%b'; do
  echo "get $k -> $(curl -s -g -w ' [%{http_code}]' "$R/riak/$B/$k")"
done
req "keys" "$R/buckets/$B/keys?keys=stream"
req "keys=true" "$R/buckets/$B/keys?keys=true"
echo "delete a+b $(code -XDELETE "$R/riak/$B/a+b"), then get a%20b -> $(code "$R/riak/$B/a%20b")"
echo "counter key with +: $(code -XPUT "$R/buckets/cmp_p2_cnt/props" -H 'Content-Type: application/json' -d '{"props":{"allow_mult":true}}')"
echo "  incr c+1 -> $(curl -s -XPOST "$R/buckets/cmp_p2_cnt/counters/c+1?returnvalue=true" -d 2), get c%201 -> $(curl -s "$R/buckets/cmp_p2_cnt/counters/c%201")"
keys_of() { # bucket: one key per line, URL-escaped
  curl -s "$R/buckets/$1/keys?keys=true" | grep -o '"[^"]*"' | tail -n +2 | tr -d '"' \
    | sed 's/%/%25/g; s/ /%20/g; s/+/%2B/g; s#/#%2F#g; s/;/%3B/g'
}
keys_of $B | while IFS= read -r k; do curl -s -o /dev/null -XDELETE "$R/riak/$B/$k"; done
curl -s -o /dev/null -XDELETE "$R/riak/cmp_p2_cnt/c+1"
req "keys at once after deleting all of them (tombstones)" "$R/buckets/$B/keys?keys=true"
t0=$(now)
for _ in $(seq 1 100); do [ "$(curl -s "$R/buckets/$B/keys?keys=true")" = '{"keys":[]}' ] && break; sleep 0.1; done
echo "keys list empty after $(($(now) - t0)) ms"

echo "# SCHEMA AND INDEX ERRORS"
req "put schema, malformed XML" -XPUT "$R/search/schema/cmp_p2_bad" -H 'Content-Type: application/xml' --data-binary '<schema name="x"'
req "put schema, no uniqueKey/types" -XPUT "$R/search/schema/cmp_p2_bad" -H 'Content-Type: application/xml' --data-binary '<?xml version="1.0"?><schema name="cmp_p2_bad" version="1.5"><fields><field name="a" type="string"/></fields></schema>'
req "get missing schema" "$R/search/schema/cmp_p2_none"
req "put index, unknown schema" -XPUT "$R/search/index/cmp_p2_noschema" -H 'Content-Type: application/json' -d '{"schema":"cmp_p2_none"}'
req "get index after failed put" "$R/search/index/cmp_p2_noschema"

echo "# INDEX SETUP, FIRST RUN (fresh bucket and index)"
I=cmp_p2_ens
echo "reset props $(code -XDELETE "$R/buckets/$I/props")"
sleep "$SLEEP_RESET"
echo "delete index $(code -XDELETE "$R/search/index/$I")"
wait_gone $I
put_schema $I "$V1"
req "get schema" "$R/search/schema/$I"
put_index $I $I
echo "  at once: GET index $(code "$R/search/index/$I"), in cores: $(in_cores $I && echo yes || echo no)"
wait_index $I
req "put index again while it exists" -XPUT "$R/search/index/$I" -H 'Content-Type: application/json' -d "{\"schema\":\"$I\"}"
echo "put props $(props $I '{"search_index":"cmp_p2_ens","last_write_wins":false}')"
jput $I d1 '{"repair_stage":"s","color":"red","size":"L"}'
jput $I d2 '{"repair_stage":"s","color":"red"}'
wait_found $I 'color:red' 2 10

echo "# SCHEMA UPLOADED AGAIN, INDEX KEPT (color removed, size added)"
echo "core schema before: $(core_field $I schema) $(core_field $I startTime)"
put_schema $I "$V2"
sleep 3
echo "core schema after:  $(core_field $I schema) $(core_field $I startTime)"
echo "color:red -> $(found $I 'color:red'), size:L -> $(found $I 'size:L')"
jput $I d3 '{"repair_stage":"s","color":"red","size":"L"}'
sleep 3
echo "after put of d3: color:red -> $(found $I 'color:red'), size:L -> $(found $I 'size:L')"
jput $I d1 '{"repair_stage":"s","color":"red","size":"L"}'
sleep 3
echo "after re-put of d1: color:red -> $(found $I 'color:red'), size:L -> $(found $I 'size:L')"

echo "# INDEX SETUP, SECOND RUN (index in use with data, schema v2 uploaded again)"
echo "reset props $(code -XDELETE "$R/buckets/$I/props")"
sleep "$SLEEP_RESET"
t0=$(now); echo "delete index $(code -XDELETE "$R/search/index/$I") in $(($(now) - t0)) ms"
echo "  at once: GET index $(code "$R/search/index/$I")"
wait_gone $I
put_schema $I "$V2"
put_index $I $I
wait_index $I
echo "put props $(props $I '{"search_index":"cmp_p2_ens","last_write_wins":false}')"
sleep 3
echo "*:* -> $(found $I '*:*') (3 objects in the bucket), color:red -> $(found $I 'color:red'), size:L -> $(found $I 'size:L')"
jput $I d2 '{"repair_stage":"s","color":"red","size":"L"}'
sleep 3
echo "after re-put of d2: *:* -> $(found $I '*:*'), color:red -> $(found $I 'color:red'), size:L -> $(found $I 'size:L')"
echo "waiting 60 s for anti-entropy"; sleep 60
echo "after 60 s: *:* -> $(found $I '*:*')"

echo "# PROPS AT ONCE AFTER INDEX CREATION, PUT WHILE THE INDEX IS NOT READY"
J=cmp_p2_imm
put_schema $J "$V1"
put_index $J $J
echo "  at once: GET index $(code "$R/search/index/$J"), in cores: $(in_cores $J && echo yes || echo no)"
echo "put props at once $(props $J '{"search_index":"cmp_p2_imm"}')"
jput $J early '{"repair_stage":"early"}'
echo "  in cores after the put: $(in_cores $J && echo yes || echo no)"
wait_index $J
wait_found $J 'repair_stage:early' 1 20
echo "get props search_index: $(curl -s "$R/buckets/$J/props" | grep -o '"search_index":"[^"]*"')"
jput $J late '{"repair_stage":"late"}'
wait_found $J 'repair_stage:late' 1 10

echo "# PROPS AND PUT WHILE THE INDEX IS BEING CREATED"
K=cmp_p2_slow
put_schema $K "$V1"
put_index $K $K > /dev/shm/cmp_p2_put_index.txt &
sleep 1
echo "1 s into the index creation: GET index $(code "$R/search/index/$K"), in cores: $(in_cores $K && echo yes || echo no)"
echo "put props $(props $K '{"search_index":"cmp_p2_slow"}')"
jput $K during '{"repair_stage":"during"}'
wait
cat /dev/shm/cmp_p2_put_index.txt; rm -f /dev/shm/cmp_p2_put_index.txt
echo "get props search_index: $(curl -s "$R/buckets/$K/props" | grep -o '"search_index":"[^"]*"')"
wait_found $K 'repair_stage:during' 1 10
echo "put props after creation $(props $K '{"search_index":"cmp_p2_slow"}')"
jput $K after '{"repair_stage":"after"}'
wait_found $K 'repair_stage:after' 1 10

echo "# SEARCH_INDEX SET ON A BUCKET THAT ALREADY HOLDS DATA"
P=cmp_p2_pre
jput $P old1 '{"repair_stage":"old"}'
jput $P old2 '{"repair_stage":"old"}'
echo "put props $(props $P '{"search_index":"cmp_p2_imm"}')"
sleep 3
echo "repair_stage:old -> $(found $J 'repair_stage:old') (2 objects written before)"
jput $P old1 '{"repair_stage":"old"}'
sleep 3
echo "after re-put of old1 -> $(found $J 'repair_stage:old')"
echo "two buckets on one index: _yz_rb facet $(curl -s "$R/search/query/$J?wt=json&rows=0&q=*:*&facet=true&facet.field=_yz_rb" | grep -o '"_yz_rb":\[[^]]*\]')"

echo "# URL LENGTH"
# Longest path + query string answered 200, with one long term: q=repair_stage:xxxx...
url_of() { echo "/search/query/$J?wt=json&rows=0&q=repair_stage:$(head -c "$1" /dev/zero | tr '\0' x)"; }
lo=10; hi=20000
while [ $((hi - lo)) -gt 1 ]; do
  mid=$(((lo + hi) / 2))
  [ "$(code "$R$(url_of $mid)")" = 200 ] && lo=$mid || hi=$mid
done
echo "longest accepted: $(url_of $lo | wc -c) bytes of path and query (without the newline: minus 1)"
echo "one byte more:"
curl -s -g -w '\n[%{http_code} %{content_type}]\n' "$R$(url_of $hi)" | cut -c1-400
echo "twice as long:"
curl -s -g -w '\n[%{http_code} %{content_type}]\n' "$R$(url_of $((hi * 2)))" | cut -c1-400
# Number of values in a grouped OR: q=repair_stage:(a OR a ...), short enough to stay under the URL limit
or_q() { local s="repair_stage:(a"; for _ in $(seq 1 "$1"); do s+="+OR+a"; done; echo "$s)"; }
or_of() { echo "/search/query/$J?wt=json&rows=0&q=$(or_q "$1")"; }
lo=1; hi=1500
while [ $((hi - lo)) -gt 1 ]; do
  mid=$(((lo + hi) / 2))
  [ "$(code "$R$(or_of $mid)")" = 200 ] && lo=$mid || hi=$mid
done
echo "longest grouped OR accepted: $((lo + 1)) values, $(or_of $lo | wc -c) bytes"
echo "one value more: $(curl -s -g -w ' [%{http_code} %{content_type}]' "$R$(or_of $hi)" | grep -o "': too many.*")"
echo "1025 values in two groups: $(code "$R/search/query/$J?wt=json&rows=0&q=$(or_q 511)+OR+$(or_q 512)")"
echo "1025 clauses at top level: $(code "$R/search/query/$J?wt=json&rows=0&q=$(or_q 1024 | sed 's/^repair_stage:(//; s/)$//; s/OR+a/OR+repair_stage:a/g; s/^a/repair_stage:a/')")"

echo "# CLEANUP"
echo "reset props $(code -XDELETE "$R/buckets/$I/props") $(code -XDELETE "$R/buckets/$J/props") $(code -XDELETE "$R/buckets/$P/props") $(code -XDELETE "$R/buckets/$K/props")"
echo "delete indexes $(code -XDELETE "$R/search/index/$I") $(code -XDELETE "$R/search/index/$J") $(code -XDELETE "$R/search/index/$K")"
for b in $I $J $P $K; do
  keys_of $b | while IFS= read -r k; do curl -s -o /dev/null -XDELETE "$R/riak/$b/$k"; done
done
wait_gone $I
wait_gone $J
wait_gone $K
