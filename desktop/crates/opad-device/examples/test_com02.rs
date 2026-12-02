use bytes::BytesMut;
use opad_protocol::proto::{self, host_to_device::Payload, HostToDevice};
use opad_protocol::{decode_device_message_framed, encode_host_message_as, Framing};
use std::io::{Read, Write};
use std::time::{Duration, Instant};

/// A false header (`AA 55` or `AA 5A` claiming 4096 bytes), then a HostStatus
/// every 50 ms for 2 s, then a Hello: the pad must drop the false header 500 ms
/// after it started, not wait for 4096 bytes, and answer within 1 s (F5-01)
fn false_header_phase(
    port: &mut Box<dyn serialport::SerialPort>,
    framing: Framing,
) -> Result<(), Box<dyn std::error::Error>> {
    let magic = if framing == Framing::Checked {
        0x5A
    } else {
        0x55
    };
    port.write_all(&[0xAA, magic, 0x00, 0x10])?;
    port.flush()?;
    let status = HostToDevice {
        sequence_number: 200,
        payload: Some(Payload::HostStatus(proto::HostStatus {
            tosu_connected: false,
            playing: false,
            play_id: 0,
            osu_active: false,
        })),
    };
    let status = encode_host_message_as(&status, framing)?;
    let until = Instant::now() + Duration::from_secs(2);
    while Instant::now() < until {
        port.write_all(&status)?;
        port.flush()?;
        std::thread::sleep(Duration::from_millis(50));
    }
    let hello = encode_host_message_as(&hello_msg(202, framing == Framing::Checked), framing)?;
    port.write_all(&hello)?;
    port.flush()?;
    match await_hello_ack(port, Duration::from_secs(1))? {
        Some(_) => Ok(()),
        None => panic!(
            "✗ COM-02 FAIL: no HelloAck within 1 s after a false {:?} header and 2 s of traffic",
            framing
        ),
    }
}

fn hello_msg(seq: u32, frame_crc: bool) -> HostToDevice {
    HostToDevice {
        sequence_number: seq,
        payload: Some(Payload::Hello(proto::Hello {
            protocol_version: 1,
            client_version: "com02-test-v1".to_string(),
            he_calibration: false,
            frame_crc,
            config_revision: 0,
            claim_ownership_ack: false,
        })),
    }
}

/// Reads until a HelloAck arrives or `within` passes
fn await_hello_ack(
    port: &mut Box<dyn serialport::SerialPort>,
    within: Duration,
) -> Result<Option<proto::HelloAck>, Box<dyn std::error::Error>> {
    let mut in_buf = BytesMut::with_capacity(1024);
    let mut temp = [0u8; 256];
    let start = Instant::now();
    while start.elapsed() < within {
        match port.read(&mut temp) {
            Ok(n) if n > 0 => {
                in_buf.extend_from_slice(&temp[..n]);
                while let Ok(Some((msg, _))) = decode_device_message_framed(&mut in_buf, None) {
                    if let Some(proto::device_to_host::Payload::HelloAck(ack)) = msg.payload {
                        return Ok(Some(ack));
                    }
                }
            }
            Ok(_) => {}
            Err(ref e) if e.kind() == std::io::ErrorKind::TimedOut => {}
            Err(e) => return Err(e.into()),
        }
    }
    Ok(None)
}

fn main() -> Result<(), Box<dyn std::error::Error>> {
    let port_name = opad_device::find_target_port().expect("OPad not found on USB!");
    println!("Testing COM-02 against device on {}", port_name);

    let mut port = serialport::new(&port_name, 115_200)
        .timeout(Duration::from_millis(50))
        .open()?;

    println!("Phase 1: Injecting 512 bytes of random garbage noise...");
    let garbage: Vec<u8> = (0..512).map(|i| (i * 37 + 11) as u8).collect();
    port.write_all(&garbage)?;
    port.flush()?;
    std::thread::sleep(Duration::from_millis(100));

    println!("Phase 2: Injecting invalid frame with oversized length prefix (0x7FFFFFFF)...");
    let oversized = vec![0xFF, 0xFF, 0xFF, 0x7F, 0xAA, 0xBB, 0xCC, 0xDD];
    port.write_all(&oversized)?;
    port.flush()?;
    std::thread::sleep(Duration::from_millis(100));

    println!("Phase 3: Injecting invalid protobuf bytes with short length (16 bytes)...");
    let bad_proto = vec![
        0x10, 0x00, 0x00, 0x00, // length 16
        0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF,
        0xFF,
    ];
    port.write_all(&bad_proto)?;
    port.flush()?;
    std::thread::sleep(Duration::from_millis(200));

    println!("Phase 4: Sending valid Hello envelope to verify recovery...");
    let encoded = encode_host_message_as(&hello_msg(101, false), Framing::Marked)?;
    port.write_all(&encoded)?;
    port.flush()?;

    println!("Phase 5: Reading back response from device...");
    let received_ack = await_hello_ack(&mut port, Duration::from_secs(3))?;

    let Some(ack) = received_ack else {
        panic!("✗ COM-02 FAIL: Device did not respond with HelloAck after malformed frames (possible hang/crash)");
    };
    println!("  Device ID:        {}", ack.device_id);
    println!("  Board Profile:    {}", ack.board_profile);
    println!("  Firmware Version: {}", ack.firmware_version);
    println!(
        "  Counters:         {} / {}",
        ack.lifetime_key1, ack.lifetime_key2
    );

    println!("Phase 6: False marked header (AA 55, 4096 bytes), then 2 s of HostStatus...");
    false_header_phase(&mut port, Framing::Marked)?;
    println!(
        "Phase 7: False checked header (AA 5A, 4096 bytes), then 2 s of checked HostStatus..."
    );
    false_header_phase(&mut port, Framing::Checked)?;

    println!(
        "✓ COM-02 PASS: Device recovered cleanly from malformed frames and false headers and responded to Hello!"
    );
    Ok(())
}
