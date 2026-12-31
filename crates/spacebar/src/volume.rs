//! Listen for default sink changes on PulseAudio or PipeWire's Pulse socket.
use super::{
    Item, Tone, Update,
    config::Volume,
    preview::{Meter, Preview},
};
use anyhow::{Context, Result};
use pulseaudio::protocol::{self as p, Command, SubscriptionMask};
use smithay_client_toolkit::reexports::calloop::channel::SyncSender;
use std::{io::BufReader, os::unix::net::UnixStream, thread, time::Duration};

fn connect() -> Result<(BufReader<UnixStream>, u16)> {
    let path = pulseaudio::socket_path_from_env().context("missing PulseAudio socket")?;
    let mut io = BufReader::new(UnixStream::connect(path)?);
    io.get_ref()
        .set_read_timeout(Some(Duration::from_secs(3)))?;
    io.get_ref()
        .set_write_timeout(Some(Duration::from_secs(3)))?;
    let cookie = pulseaudio::cookie_path_from_env()
        .and_then(|path| std::fs::read(path).ok())
        .unwrap_or_default();
    p::write_command_message(
        io.get_mut(),
        0,
        &Command::Auth(p::AuthParams {
            version: p::MAX_VERSION,
            supports_shm: false,
            supports_memfd: false,
            cookie,
        }),
        p::MAX_VERSION,
    )?;
    let (_, auth) = p::read_reply_message::<p::AuthReply>(&mut io, p::MAX_VERSION)?;
    let version = p::MAX_VERSION.min(auth.version);
    let mut props = p::Props::new();
    props.set(p::Prop::ApplicationName, c"Spacebar");
    p::write_command_message(io.get_mut(), 1, &Command::SetClientName(props), version)?;
    p::read_reply_message::<p::SetClientNameReply>(&mut io, version)?;
    Ok((io, version))
}

fn tone(cfg: &Volume, percent: u16, muted: bool) -> Tone {
    if muted {
        Tone::Normal
    } else {
        cfg.tone(f64::from(percent))
    }
}

fn watch(tx: &SyncSender<Update>, cfg: &Volume) -> Result<()> {
    let (mut events, v) = connect()?;
    p::write_command_message(
        events.get_mut(),
        2,
        &Command::Subscribe(SubscriptionMask::SINK | SubscriptionMask::SERVER),
        v,
    )?;
    p::read_ack_message(&mut events)?;
    events.get_ref().set_read_timeout(None)?;
    // Keep unsolicited events off the query connection.
    let (mut io, version) = connect()?;
    loop {
        p::write_command_message(io.get_mut(), 2, &Command::GetServerInfo, version)?;
        let (_, server) = p::read_reply_message::<p::ServerInfo>(&mut io, version)?;
        let name = server.default_sink_name.context("no default sink")?;
        p::write_command_message(
            io.get_mut(),
            3,
            &Command::GetSinkInfo(p::GetSinkInfo {
                index: None,
                name: Some(name),
            }),
            version,
        )?;
        let (_, sink) = p::read_reply_message::<p::SinkInfo>(&mut io, version)?;
        let volume = sink
            .cvolume
            .channels()
            .iter()
            .map(|v| v.as_u32())
            .max()
            .unwrap_or_default();
        let percent =
            (f64::from(volume) * 100. / f64::from(p::Volume::NORM.as_u32())).round() as u16;
        let text = if sink.muted {
            "Muted".into()
        } else {
            format!("♪ {percent}%")
        };
        let tone = tone(cfg, percent, sink.muted);
        let meter = Meter {
            name: if sink.muted {
                "Volume · muted"
            } else {
                "Volume"
            }
            .into(),
            percent,
            caption: sink
                .description
                .map(|v| v.to_string_lossy().replace(char::is_control, ""))
                .unwrap_or_else(|| "Default output".into()),
            tone: if sink.muted {
                Tone::Muted
            } else {
                tone.highlight()
            },
        };
        if tx
            .send(Update::Module(
                "volume".into(),
                Some(
                    Item::new(text, tone)
                        .value(serde_json::json!({"percent":percent,"muted":sink.muted}))
                        .preview(Preview::Meters(vec![meter])),
                ),
            ))
            .is_err()
        {
            return Ok(());
        }
        p::read_command_message(&mut events, v)?;
    }
}

pub fn start(tx: SyncSender<Update>, cfg: Volume) -> std::io::Result<()> {
    thread::Builder::new()
        .name("spacebar-volume".into())
        .spawn(move || {
            while watch(&tx, &cfg).is_err() {
                if tx.send(Update::Module("volume".into(), None)).is_err() {
                    break;
                }
                thread::sleep(Duration::from_secs(30));
            }
        })?;
    Ok(())
}

#[test]
fn muted_output_does_not_warn() {
    let cfg = Volume::default();
    assert_eq!(tone(&cfg, 100, false), Tone::Normal);
    assert_eq!(tone(&cfg, 101, false), Tone::Warning);
    assert_eq!(tone(&cfg, 101, true), Tone::Normal);
}
