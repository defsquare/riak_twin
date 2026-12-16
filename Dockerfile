# docker build -t riak-twin .
# docker run -d --name riak-twin -p 127.0.0.1:8098:8098 -p 127.0.0.1:8093:8093 -v riak-twin:/data riak-twin
FROM rust:1.100-alpine AS build
RUN apk add --no-cache musl-dev
WORKDIR /src
COPY . .
RUN cargo build --release --locked -p riak-twin && mkdir /empty

FROM scratch
COPY --from=build /src/target/release/riak-twin /riak-twin
COPY --from=build --chown=65532:65532 /empty /data
USER 65532:65532
VOLUME /data
EXPOSE 8098 8093
# The ports are opened to the machine by `docker run -p`, on 127.0.0.1 only as written above.
ENTRYPOINT ["/riak-twin", "--http", "0.0.0.0:8098", "--solr", "0.0.0.0:8093"]
CMD ["--data-dir", "/data"]
