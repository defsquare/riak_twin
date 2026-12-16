%% The rules of crates/twin-index/src/erlang.rs as a Yokozuna extractor, to make a
%% test Riak index Erlang terms the way the twin does. See the README for its use.
-module(twin_flat_extractor).
-export([extract/1, extract/2]).

extract(Value) -> extract(Value, []).

%% Riak decodes an object of this content type when it stores it, so indexing
%% gives the term itself; `PUT /search/extract` gives the bytes.
extract(Bytes = <<131, _/binary>>, _Opts) -> fields(binary_to_term(Bytes));
extract(Term, _Opts) -> fields(Term).

fields(Term) -> lists:reverse(walk(<<>>, Term, [])).

walk(Name, List, Acc) when is_list(List) ->
    lists:foldl(fun(Element, A) -> element(Name, Element, A) end, Acc, List);
walk(<<>>, _, Acc) -> Acc;
walk(Name, Value, Acc) ->
    case text(Value) of
        skip -> Acc;
        Text -> [{Name, Text} | Acc]
    end.

element(Name, {K, V}, Acc) ->
    case key(K) of
        skip -> Acc;
        Key when Name =:= <<>> -> walk(Key, V, Acc);
        Key -> walk(<<Name/binary, "_", Key/binary>>, V, Acc)
    end;
element(Name, Value, Acc) -> walk(Name, Value, Acc).

key(<<>>) -> skip;
key('') -> skip;
key(K) when is_atom(K) -> atom_to_binary(K, utf8);
key(K) when is_binary(K); is_integer(K) -> text(K);
key(_) -> skip.

text(nil) -> skip;
text(V) when is_atom(V) -> atom_to_binary(V, utf8);
text(V) when is_integer(V) -> list_to_binary(integer_to_list(V));
text(V) when is_float(V) -> list_to_binary(mochinum:digits(V));
text(V) when is_binary(V) ->
    case unicode:characters_to_binary(V) of
        V -> V;
        _ -> skip
    end;
text(_) -> skip.
