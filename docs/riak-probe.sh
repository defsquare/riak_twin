#!/bin/bash
# Records how stock Riak KV 2.2.3 / Solr 4.10.4 answers the requests the twin supports.
# The expected output is in riak-2.2.3-probe.txt. Run it inside a throwaway, healthy container:
#
#   docker run -d --name riak-probe riak-kv:2.2.3      # image built from docker/riak
#   docker cp docs/riak-probe.sh riak-probe:/tmp/
#   docker exec riak-probe bash /tmp/riak-probe.sh
#   docker rm -fv riak-probe
#
# Solr's responseHeader is cut from the output (it lists internal partition filters).
R=http://127.0.0.1:8098
req() { # label, curl args...
  local label=$1; shift
  echo "## $label"
  curl -s -g -w '\n[%{http_code} %{content_type}]\n' "$@" \
    | sed -E 's/^\{"responseHeader".*"[(]?_yz_pn:[^"]*".*\}\},"(response|grouped|error)"/{"\1"/' | cut -c1-1800
}
q() { # label, query string after ?
  req "$1 :: $2" "$R/search/query/probe?wt=json&$2"
}

cat > /tmp/probe.xml <<'XML'
<?xml version="1.0" encoding="UTF-8" ?>
<schema name="probe" version="1.5">
 <fields>
  <field name="type" type="string" multiValued="false" indexed="true" />
  <field name="repair_stage" type="string" multiValued="false" indexed="true" />
  <field name="detail_depot_id" type="string" multiValued="false" indexed="true" />
  <field name="detail_ticket_id" type="string" multiValued="false" indexed="true" />
  <field name="detail_rushed" type="boolean" multiValued="false" indexed="true" />
  <field name="depot_list" type="string" multiValued="true" indexed="true" />
  <field name="_yz_id"   type="_yz_str" indexed="true" stored="true"  multiValued="false" required="true"/>
  <field name="_yz_ed"   type="_yz_str" indexed="true" stored="false" multiValued="false"/>
  <field name="_yz_pn"   type="_yz_str" indexed="true" stored="false" multiValued="false"/>
  <field name="_yz_fpn"  type="_yz_str" indexed="true" stored="false" multiValued="false"/>
  <field name="_yz_vtag" type="_yz_str" indexed="true" stored="false" multiValued="false"/>
  <field name="_yz_rk"   type="_yz_str" indexed="true" stored="true"  multiValued="false"/>
  <field name="_yz_rt"   type="_yz_str" indexed="true" stored="true"  multiValued="false"/>
  <field name="_yz_rb"   type="_yz_str" indexed="true" stored="true"  multiValued="false"/>
  <field name="_yz_err"  type="_yz_str" indexed="true" stored="false" multiValued="false"/>
  <dynamicField name="*_id"  type="string" indexed="true" stored="true" multiValued="false"/>
  <dynamicField name="detail_step_log_*" type="ignored"/>
  <dynamicField name="*_int" type="int" indexed="true" stored="true"/>
  <dynamicField name="*_dt"  type="date" indexed="true" stored="true"/>
  <dynamicField name="*" type="ignored"/>
 </fields>
 <uniqueKey>_yz_id</uniqueKey>
 <types>
  <fieldType name="string" class="solr.StrField" sortMissingLast="true"/>
  <fieldType name="int" class="solr.TrieIntField" sortMissingLast="true"/>
  <fieldType name="date" class="solr.TrieDateField" sortMissingLast="true"/>
  <fieldType name="boolean" class="solr.BoolField" sortMissingLast="true"/>
  <fieldType name="_yz_str" class="solr.StrField" sortMissingLast="true"/>
  <fieldtype name="ignored" stored="false" indexed="false" multiValued="true" class="solr.StrField"/>
 </types>
</schema>
XML

echo "# ADMIN"
req "get index before creation" $R/search/index/probe
req "put schema" -XPUT $R/search/schema/probe -H 'Content-Type: application/xml' --data-binary @/tmp/probe.xml
sleep 2
req "put index" -XPUT $R/search/index/probe -H 'Content-Type: application/json' -d '{"schema":"probe"}'
for i in $(seq 1 30); do [ "$(curl -s -o /dev/null -w '%{http_code}' $R/search/index/probe)" = 200 ] && break; sleep 1; done
req "get index" $R/search/index/probe
sleep 8
req "put prop search_index" -XPUT $R/buckets/probe/props -H 'Content-Type: application/json' -d '{"props":{"search_index":"probe"}}'
req "put prop allow_mult" -XPUT $R/buckets/probe/props -H 'Content-Type: application/json' -d '{"props":{"allow_mult":false}}'
req "put prop last_write_wins" -XPUT $R/buckets/probe/props -H 'Content-Type: application/json' -d '{"props":{"last_write_wins":false}}'
req "get props" $R/buckets/probe/props
req "put prop unknown index" -XPUT $R/buckets/other/props -H 'Content-Type: application/json' -d '{"props":{"search_index":"nope"}}'

put() { curl -s -o /dev/null -w "put $1 %{http_code}\n" -XPUT "$R/riak/probe/$1?returnbody=true" -H 'Content-Type: application/json' -d "$2"; }
echo "# DATA"
put k1 '{"type":"a","repair_stage":"sold","detail_depot_id":"100","detail_ticket_id":"r1","detail_rushed":true,"depot_list":["100","200"],"detail_received_dt":"2026-01-01T10:00:00Z","n_int":3,"detail_rider_id":"c1"}'
put k2 '{"type":"a","repair_stage":"canceled","detail_depot_id":"100","detail_ticket_id":"r1","detail_rushed":false,"depot_list":["200"],"detail_received_dt":"2026-01-02T10:00:00Z","n_int":10}'
put k3 '{"type":"b","repair_stage":"allocated","detail_depot_id":"200","detail_ticket_id":"r2","detail_received_dt":"2026-01-03T10:00:00Z","n_int":2,"detail_rider_id":"c2"}'
put k4 '{"type":"b","repair_stage":"allocated","detail_depot_id":"200","detail_ticket_id":"r3","detail_rushed":true,"unknown":"dropped","detail_step_log_x_id":"dropped"}'
put K5 '{"repair_stage":"Sold","detail_depot_id":"0100","detail_rider_id":"","detail_received_dt":"2999-01-01T00:00:00Z"}'
put k6 '{"repair_stage":"sold","detail_received_dt":"not a date"}'
sleep 3

echo "# QUERIES"
q "all, default sort" 'q=*:*&rows=100&sort=_yz_rk+desc&fl=_yz_rk'
q "all fields" 'q=_yz_rk:k1&rows=1&start=0&fl=*'
q "stored dropped fields" 'q=_yz_rk:k4&fl=*'
q "unparsable date doc" 'q=_yz_rk:k6&fl=*'
q "doc flagged with extraction error" 'q=_yz_err:1&fl=*'
q "rows=0" 'q=*:*&rows=0'
q "no rows param" 'q=*:*&fl=_yz_rk'
q "empty q" 'q=&rows=10&fl=_yz_rk'
q "term case sensitive" 'q=repair_stage:sold&fl=_yz_rk'
q "grouped OR" 'q=repair_stage:(sold+OR+canceled)&fl=_yz_rk&sort=_yz_rk+asc'
q "implicit operator" 'q=repair_stage:sold+detail_depot_id:200&fl=_yz_rk&sort=_yz_rk+asc'
q "A OR B AND C" 'q=repair_stage:sold+OR+repair_stage:allocated+AND+detail_ticket_id:r2&fl=_yz_rk&sort=_yz_rk+asc'
q "A AND B OR C" 'q=repair_stage:allocated+AND+detail_ticket_id:r2+OR+repair_stage:sold&fl=_yz_rk&sort=_yz_rk+asc'
q "top-level negation" 'q=-repair_stage:(sold+OR+canceled)&fl=_yz_rk&sort=_yz_rk+asc'
q "AND -neg" 'q=detail_depot_id:100+AND+-repair_stage:(sold)&fl=_yz_rk&sort=_yz_rk+asc'
q "AND !(..)" 'q=detail_depot_id:100+AND+!(repair_stage:sold+AND+detail_rushed:true)&fl=_yz_rk&sort=_yz_rk+asc'
q "AND NOT" 'q=detail_depot_id:100+AND+NOT+repair_stage:canceled&fl=_yz_rk&sort=_yz_rk+asc'
q "nested pure negative" 'q=detail_depot_id:(100+OR+200)+AND+repair_stage:(-(canceled+OR+sold))&fl=_yz_rk&sort=_yz_rk+asc'
q "nested pure negative in parens" 'q=detail_depot_id:100+AND+(-repair_stage:sold)&fl=_yz_rk&sort=_yz_rk+asc'
q "A OR -B" 'q=detail_depot_id:100+OR+-repair_stage:sold&fl=_yz_rk&sort=_yz_rk+asc'
q "missing field idiom" 'q=type:(a+OR+b)+AND+(detail_rider_id:(c1)+OR+(*:*+-detail_rider_id:*))&fl=_yz_rk&sort=_yz_rk+asc'
q "missing via range" 'q=type:(a+OR+b)+AND+-detail_rider_id:[*+TO+*]&fl=_yz_rk&sort=_yz_rk+asc'
q "empty string field exists" 'q=detail_rider_id:*&fl=_yz_rk,detail_rider_id&sort=_yz_rk+asc'
q "wildcards" 'q=_yz_rk:*k*&fl=_yz_rk&sort=_yz_rk+asc'
q "wildcard value list" 'q=detail_depot_id:(*)&fl=_yz_rk&sort=_yz_rk+asc'
q "question mark wildcard" 'q=_yz_rk:k?&fl=_yz_rk&sort=_yz_rk+asc'
q "escaped char" 'q=_yz_rk:k\-1&fl=_yz_rk'
q "quoted" 'q=repair_stage:%22sold%22&fl=_yz_rk&sort=_yz_rk+asc'
q "date range open" 'q=detail_received_dt:[2026-01-02T00:00:00Z+TO+*]&fl=_yz_rk&sort=_yz_rk+asc'
q "date range 5-digit fraction" 'q=detail_received_dt:[*+TO+2026-01-02T23:00:00.00000Z]&fl=_yz_rk&sort=_yz_rk+asc'
q "NOW" 'q=detail_received_dt:[*+TO+NOW]&fl=_yz_rk&sort=_yz_rk+asc'
q "NOW-7DAY" 'q=detail_received_dt:[*+TO+NOW-7DAY]&fl=_yz_rk&sort=_yz_rk+asc'
q "bad date" 'q=detail_received_dt:[2026-01-02+TO+*]&fl=_yz_rk'
q "lowercase to" 'q=detail_received_dt:[*+to+NOW]&fl=_yz_rk'
q "boolean" 'q=detail_rushed:true&fl=_yz_rk&sort=_yz_rk+asc'
q "multivalued" 'q=depot_list:200&fl=_yz_rk,depot_list&sort=_yz_rk+asc'
q "unknown field in q" 'q=nofield:x&fl=_yz_rk'
q "syntax error" 'q=repair_stage:(sold&fl=_yz_rk'
q "AND at end" 'q=repair_stage:sold+AND+&fl=_yz_rk'
q "sort date missing last desc" 'q=*:*&fl=_yz_rk&sort=detail_received_dt+desc,_yz_rk+asc'
q "sort date missing last asc" 'q=*:*&fl=_yz_rk&sort=detail_received_dt+asc,_yz_rk+asc'
q "sort 4 keys" 'q=*:*&fl=_yz_rk&sort=detail_received_dt+desc,detail_rushed+desc,n_int+desc,_yz_rk+asc'
q "sort unknown field" 'q=*:*&fl=_yz_rk&sort=nofield+asc'
q "sort int" 'q=*:*&fl=_yz_rk&sort=n_int+asc,_yz_rk+asc'
q "cursor page 1" 'q=*:*&fl=_yz_rk&rows=4&sort=_yz_rk+desc,_yz_id+asc&cursorMark=*'
q "cursor without unique key" 'q=*:*&fl=_yz_rk&rows=4&sort=_yz_rk+desc&cursorMark=*'
q "cursor with start" 'q=*:*&fl=_yz_rk&rows=4&start=1&sort=_yz_rk+desc,_yz_id+asc&cursorMark=*'
q "cursor garbage" 'q=*:*&fl=_yz_rk&rows=4&sort=_yz_rk+desc,_yz_id+asc&cursorMark=zzz'
C=$(curl -s -g "$R/search/query/probe?wt=json&q=*:*&fl=_yz_rk&rows=4&sort=_yz_rk+desc,_yz_id+asc&cursorMark=*" | sed 's/.*"nextCursorMark":"\([^"]*\)".*/\1/')
q "cursor page 2, raw mark in URL" "q=*:*&fl=_yz_rk&rows=4&sort=_yz_rk+desc,_yz_id+asc&cursorMark=$C"
C2=$(curl -s -G "$R/search/query/probe" --data-urlencode "cursorMark=$C" -d 'wt=json&q=*:*&fl=_yz_rk&rows=4&sort=_yz_rk+desc,_yz_id+asc' | sed 's/.*"nextCursorMark":"\([^"]*\)".*/\1/')
echo "## page 2 mark: $C2"
curl -s -G "$R/search/query/probe" --data-urlencode "cursorMark=$C2" -d 'wt=json&q=*:*&fl=_yz_rk&rows=4&sort=_yz_rk+desc,_yz_id+asc'; echo
q "group.main" 'q=type:(a+OR+b)&fl=detail_ticket_id,_yz_rk&sort=_yz_rk+asc&group=true&group.field=detail_ticket_id&group.main=true&facet=true&facet.field=detail_ticket_id&facet.mincount=1&facet.limit=-1&facet.sort=_yz_rk+asc'
q "group.main start/rows" 'q=type:(a+OR+b)&fl=_yz_rk&sort=_yz_rk+asc&rows=1&start=1&group=true&group.field=detail_ticket_id&group.main=true'
q "group not main" 'q=type:(a+OR+b)&fl=_yz_rk&sort=_yz_rk+asc&group=true&group.field=detail_ticket_id&group.main=false'
q "facet, sort=garbage, mincount 0" 'q=type:a&rows=0&facet=true&facet.field=repair_stage&facet.field=detail_rushed&facet.mincount=0&facet.limit=-1&facet.sort=_yz_rk+desc'
q "facet, no facet.sort, limit -1" 'q=*:*&rows=0&facet=true&facet.field=repair_stage&facet.limit=-1&facet.mincount=1'
q "facet, no facet.sort, no limit" 'q=*:*&rows=0&facet=true&facet.field=repair_stage&facet.mincount=1'
q "facet stray params" 'q=*:*&rows=0&facet=true&repair_stage&facet.mincount=0&facet.limit=-1&facet.sort=_yz_rk+desc&&facet.pivot.mincount=-1'
q "facet pivot" 'q=*:*&rows=0&facet=true&facet.pivot=detail_depot_id,repair_stage&facet.pivot.mincount=-1&facet.limit=-1&facet.sort=_yz_rk+desc'
req "unknown index" "$R/search/query/nope?wt=json&q=*:*"
req "POST query form" -XPOST "$R/search/query/probe" -d 'q=*:*&wt=json&rows=0'

echo "# KV"
req "get missing" $R/riak/probe/none
req "get headers" -i $R/riak/probe/k1
req "put returnbody headers" -i -XPUT "$R/riak/kv/a?returnbody=true" -H 'Content-Type: application/x-erlang-binary' --data-binary $'\x83h\x00'
req "put without returnbody" -i -XPUT "$R/riak/kv/a" -H 'Content-Type: text/plain' -d x
req "put no content type" -i -XPUT "$R/riak/kv/b" -H 'Content-Type:' -d x
V=$(curl -s -i $R/riak/kv/a | tr -d '\r' | sed -n 's/^X-Riak-Vclock: //p')
req "put newer" -XPUT "$R/riak/kv/a" -H 'Content-Type: text/plain' -H "X-Riak-Vclock: $V" -d y
req "put with stale vclock" -XPUT "$R/riak/kv/a" -H 'Content-Type: text/plain' -H "X-Riak-Vclock: $V" -d z
req "read after stale put" -i $R/riak/kv/a
req "put bad vclock" -XPUT "$R/riak/kv/a" -H 'Content-Type: text/plain' -H "X-Riak-Vclock: zzz" -d z
req "delete with vclock" -i -XDELETE $R/riak/kv/a -H "X-Riak-Vclock: $V"
req "delete missing" -i -XDELETE $R/riak/kv/never
req "get deleted at once" -i $R/riak/kv/a
req "url-escaped key put" -XPUT "$R/riak/kv/a%20b%2Fc%3Bd?returnbody=true" -H 'Content-Type: text/plain' -d esc
req "url-escaped key get" $R/riak/kv/a%20b%2Fc%3Bd
req "keys stream" -i "$R/buckets/kv/keys?keys=stream"
req "keys empty bucket" "$R/buckets/never/keys?keys=stream"
req "delete props" -XDELETE $R/buckets/kv/props

echo "# COUNTERS"
req "counter bucket without allow_mult" -XPOST "$R/buckets/cnt0/counters/c?returnvalue=true" -H 'Content-Type: application/json' -d 1
curl -s -XPUT $R/buckets/cnt/props -H 'Content-Type: application/json' -d '{"props":{"allow_mult":true}}'
req "counter get missing" $R/buckets/cnt/counters/c
req "counter incr" -i -XPOST "$R/buckets/cnt/counters/c?returnvalue=true" -H 'Content-Type: application/json' -d 5
req "counter decr" -XPOST "$R/buckets/cnt/counters/c?returnvalue=true" -H 'Content-Type: application/json' -d -2
req "counter incr no returnvalue" -XPOST "$R/buckets/cnt/counters/c" -H 'Content-Type: application/json' -d 1
req "counter bad body" -XPOST "$R/buckets/cnt/counters/c" -H 'Content-Type: application/json' -d abc
req "counter get" -i $R/buckets/cnt/counters/c

echo "# EXTRACTION AND INDEX LAG"
E=$(ls -d /usr/lib/riak/erts-*/bin | head -1)
$E/erl -noshell -boot start_clean -eval 'file:write_file("/tmp/v.bert", term_to_binary([{id,<<"b1">>},{repair,[{stage,<<"sold">>}]},{detail,nil}])), halt().'
curl -s -o /dev/null -XPUT $R/search/index/bert -H 'Content-Type: application/json' -d '{"schema":"probe"}'
sleep 10
curl -s -o /dev/null -XPUT $R/buckets/bert/props -H 'Content-Type: application/json' -d '{"props":{"search_index":"bert"}}'
curl -s -o /tmp/back.bert -w 'put erlang term %{http_code} %{content_type}\n' -XPUT "$R/riak/bert/b1?returnbody=true" -H 'Content-Type: application/x-erlang-binary' --data-binary @/tmp/v.bert
cmp /tmp/v.bert /tmp/back.bert && echo "returned body identical"
jput() { curl -s -o /dev/null -w "put $1 %{http_code}\n" -XPUT "$R/riak/bert/$1" -H 'Content-Type: application/json' -d "$2"; }
jput nested '{"repair_stage":"s1","detail":{"depot_id":"9"}}'
jput list1 '{"repair_stage":"s2","one_id":["x"],"null_id":null}'
jput list2 '{"repair_stage":"s3","two_id":["x","y"]}'
sleep 3
req "stock extractor: erlang term, nested json, lists, null" "$R/search/query/bert?wt=json&q=*:*&fl=*&sort=_yz_rk+asc"
req "pivot, full" "$R/search/query/bert?wt=json&q=*:*&rows=0&facet=true&facet.pivot=repair_stage,_yz_rt&facet.pivot.mincount=-1&facet.limit=-1"
jput nested '{"repair_stage":"new"}'
for i in $(seq 1 50); do n=$(curl -s -g "$R/search/query/bert?wt=json&q=repair_stage:new&rows=0" | sed 's/.*"numFound":\([0-9]*\).*/\1/'); [ "$n" = 1 ] && { echo "write visible in search after $i polls, 100 ms apart"; break; }; sleep 0.1; done
curl -s -o /dev/null -XDELETE $R/riak/bert/nested; sleep 2
req "after delete" "$R/search/query/bert?wt=json&q=*:*&fl=_yz_rk&sort=_yz_rk+asc"

echo "# ADMIN 2"
req "ping" $R/ping
curl -s $R/stats | tr ',' '\n' | grep -E '"(ring_members|connected_nodes|nodename)"'
req "solr cores" "http://127.0.0.1:8093/internal_solr/admin/cores?wt=json&indexInfo=false&_=1"
req "delete index while in use" -XDELETE $R/search/index/probe
req "delete props probe" -XDELETE $R/buckets/probe/props
req "delete index" -XDELETE $R/search/index/probe
req "delete missing index" -XDELETE $R/search/index/never
