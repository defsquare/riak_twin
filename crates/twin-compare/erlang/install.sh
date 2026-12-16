#!/bin/bash
# Compiles twin_flat_extractor.erl and registers it. Run it INSIDE a throwaway test Riak:
#   docker cp crates/twin-compare/erlang/. riak-ref:/tmp/erlang
#   docker exec riak-ref bash /tmp/erlang/install.sh
# Never on a shared cluster: it would replace the cluster's own extractor.
set -eu
cd "$(dirname "$0")"
node=$(sed -n 's/^nodename *= *//p' /etc/riak/riak.conf)
cookie=$(sed -n 's/^distributed_cookie *= *//p' /etc/riak/riak.conf)
[ "$node" = "riak@127.0.0.1" ] || { echo "not the test image: $node" >&2; exit 1; }
erl=$(ls -d /usr/lib*/riak/erts-*/bin/erl | head -1)
mkdir -p /tmp/twin_ebin
"$erl" -noshell -eval '{ok,_}=compile:file("twin_flat_extractor",[report,{outdir,"/tmp/twin_ebin"}]),halt().'
"$erl" -noshell -name "install@127.0.0.1" -setcookie "$cookie" -eval "
  N='$node', M=twin_flat_extractor,
  true=rpc:call(N,code,add_patha,[\"/tmp/twin_ebin\"]),
  rpc:call(N,code,purge,[M]), {module,M}=rpc:call(N,code,load_file,[M]),
  rpc:call(N,yz_extractor,register,[\"application/x-erlang-binary\",M,[overwrite]]),
  timer:sleep(2000),
  M=proplists:get_value(\"application/x-erlang-binary\",rpc:call(N,yz_extractor,get_map,[])),
  io:format(\"registered~n\"), halt()."
