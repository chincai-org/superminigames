//! T8.5, VER-31: protocol encode and decode benchmarks (PRO-1 to PRO-3,
//! PRO-10, SEC-10). Run with `cargo bench -p superminigames-protocol`;
//! `scripts/bench.sh` compares the run with the stored baseline.
//!
//! Decoding is the untrusted-input boundary, so the bound and the version
//! check are benchmarked on their own: both must reject before the body parse.

use std::hint::black_box;

use criterion::{Criterion, criterion_group, criterion_main};
use superminigames_core::game::{GameAction, Payload};
use superminigames_protocol::envelope::{
    decode_client, decode_server, encode_client, encode_server,
};
use superminigames_protocol::version::MAX_MESSAGE_BYTES;
use superminigames_protocol::{ClientEnvelope, ClientMessage, ServerEnvelope, ServerMessage};

fn client(c: &mut Criterion) {
    let envelope = ClientEnvelope::new(ClientMessage::GameInput {
        action: GameAction(vec![0, 3, 4, 0]),
    });
    let frame = match encode_client(&envelope) {
        Ok(frame) => frame,
        Err(error) => panic!("the bench message encodes: {error}"),
    };
    let wrong_version = ClientEnvelope {
        v: 99,
        msg: envelope.msg.clone(),
    };
    let wrong_version_frame = match encode_client(&wrong_version) {
        Ok(frame) => frame,
        Err(error) => panic!("the wrong-version frame encodes: {error}"),
    };
    let oversize = vec![0u8; MAX_MESSAGE_BYTES + 1];

    let mut group = c.benchmark_group("protocol_client");
    group.bench_function("encode", |b| {
        b.iter(|| black_box(encode_client(black_box(&envelope))));
    });
    group.bench_function("decode", |b| {
        b.iter(|| black_box(decode_client(black_box(&frame))));
    });
    group.bench_function("reject_oversize", |b| {
        b.iter(|| black_box(decode_client(black_box(&oversize))));
    });
    group.bench_function("reject_version", |b| {
        b.iter(|| black_box(decode_client(black_box(&wrong_version_frame))));
    });
    group.finish();
}

fn server(c: &mut Criterion) {
    let message = ServerMessage::GameEvent {
        payload: Payload(vec![1, 2, 3, 4]),
    };
    let frame = match encode_server(&ServerEnvelope::new(message.clone())) {
        Ok(frame) => frame,
        Err(error) => panic!("the bench message encodes: {error}"),
    };

    let mut group = c.benchmark_group("protocol_server");
    group.bench_function("encode", |b| {
        b.iter(|| black_box(encode_server(&ServerEnvelope::new(message.clone()))));
    });
    group.bench_function("decode", |b| {
        b.iter(|| black_box(decode_server(black_box(&frame))));
    });
    group.finish();
}

criterion_group!(benches, client, server);
criterion_main!(benches);
