//! Run with cargo test -p ratspace-protocol --release --test network -- --ignored --nocapture
//! Loopback measures the real socket and codec path without needing a desktop or SSH keys.
use ratspace_protocol::{Kind, Packet};
use std::{
    io::BufWriter,
    net::{TcpListener, TcpStream},
    thread,
    time::Instant,
};

#[test]
#[ignore = "network benchmark, run in release mode"]
fn loopback() {
    let mut seed = 42u32;
    let noise = (0..256 * 1024)
        .map(|_| {
            seed ^= seed << 13;
            seed ^= seed >> 17;
            seed ^= seed << 5;
            seed as u8
        })
        .collect();
    for (name, kind, data, rounds) in [
        ("key", Kind::Input, vec![1; 64], 5000),
        (
            "grid",
            Kind::Grid,
            b"shell output + style ".repeat(512),
            2000,
        ),
        ("image", Kind::Grid, vec![123; 1 << 20], 150),
        ("binary", Kind::SourceReply, noise, 500),
    ] {
        let listen = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut client = TcpStream::connect(listen.local_addr().unwrap()).unwrap();
        client.set_nodelay(true).unwrap();
        let mut writer = BufWriter::new(client.try_clone().unwrap());
        let packet = Packet::new(kind, 1, data);
        let mut wire = vec![];
        packet.write(&mut wire).unwrap();
        let server = thread::spawn(move || {
            let (mut socket, _) = listen.accept().unwrap();
            socket.set_nodelay(true).unwrap();
            for _ in 0..rounds {
                let read = Packet::read(&mut socket).unwrap();
                assert_eq!(read.kind, kind);
                Packet::new(Kind::Ack, read.pane, vec![])
                    .write(&mut socket)
                    .unwrap();
            }
        });
        let mut times = Vec::new();
        for _ in 0..rounds {
            let start = Instant::now();
            packet.write(&mut writer).unwrap();
            assert_eq!(Packet::read(&mut client).unwrap().kind, Kind::Ack);
            times.push(start.elapsed());
        }
        server.join().unwrap();
        times.sort_unstable();
        println!(
            "{name}: {} B wire, median {:?}, p95 {:?}",
            wire.len(),
            times[rounds / 2],
            times[rounds * 95 / 100]
        );
    }
}
