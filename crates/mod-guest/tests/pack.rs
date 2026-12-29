use agentengine_mod::pack::{BeginBudget, Decoder, Encoder, MAX_BYTES, decode, encode};
use agentengine_mod::{Map, Value, json};

#[test]
fn every_tag_has_one_spelling() {
    let value = json!([null, false, true, 128, -1, -129, 1.5, "α", {"α":"α"}]);
    let bytes =
        [8, 9, 0, 1, 2, 3, 128, 1, 4, 0, 4, 128, 1, 5, 0, 0, 0, 0, 0, 0, 248, 63, 6, 2, 0xce, 0xb1, 9, 1, 7, 0, 7, 0];
    assert_eq!(encode(&value).unwrap(), bytes);
    assert_eq!(decode(&bytes).unwrap(), value);
    for n in 0..bytes.len() {
        assert!(decode(&bytes[..n]).is_err());
    }
}

#[test]
fn integers_and_floats_keep_all_bits() {
    for value in [
        Value::from(i64::MIN),
        Value::from(i64::MAX),
        Value::from(u64::MAX),
        Value::from(0),
        Value::from(127),
        Value::from(128),
        Value::from(-127),
        Value::from(-128),
        Value::from(-0.),
        Value::from(f64::MAX),
        Value::from(f64::from_bits(1)),
    ] {
        let back = decode(&encode(&value).unwrap()).unwrap();
        assert_eq!(back, value);
        assert_eq!(back.as_f64().unwrap().to_bits(), value.as_f64().unwrap().to_bits());
    }
}

#[test]
fn dictionaries_are_local_to_a_connection_and_an_error_adds_nothing() {
    let mut send = Encoder::default();
    let mut receive = Decoder::default();
    let first = send.encode(&json!({"a":"b"})).unwrap();
    assert_eq!(receive.decode(&first).unwrap(), json!({"a":"b"}));
    let second = send.encode(&json!("b")).unwrap();
    assert_eq!(second, [7, 1]);
    assert!(decode(&second).is_err());
    assert_eq!(receive.decode(&second).unwrap(), "b");
    assert!(receive.decode(&[6, 1, b'z', 0]).is_err());
    assert!(receive.decode(&[7, 2]).is_err());
    let large = json!(["new", "x".repeat(MAX_BYTES - 3)]);
    assert!(send.encode(&large).is_err());
    assert_eq!(send.encode(&json!("new")).unwrap(), [6, 3, b'n', b'e', b'w']);
}

#[test]
fn deferring_a_valid_packet_preserves_dictionary_numbers_for_its_retry() {
    let mut send = Encoder::default();
    let mut receive = Decoder::default();
    let first = json!({"existing": "word"});
    receive.decode(&send.encode(&first).unwrap()).unwrap();
    let next = json!([{"new":"new"}, ["existing"]]);
    assert_eq!(send.encode_within(&next, 6).unwrap(), None);
    assert!(send.encode_within(&json!("x".repeat(MAX_BYTES)), 6).is_err());
    let mut expected = Encoder::default();
    expected.encode(&first).unwrap();
    let bytes = expected.encode(&next).unwrap();
    assert_eq!(send.encode_within(&next, bytes.len()).unwrap().as_ref(), Some(&bytes));
    assert_eq!(receive.decode(&bytes).unwrap(), next);
    assert_eq!(receive.decode(&send.encode(&next).unwrap()).unwrap(), next);
}

#[test]
fn long_text_is_never_numbered_and_dictionary_growth_stops() {
    let mut send = Encoder::default();
    let mut receive = Decoder::default();
    let long = Value::from("y".repeat(129));
    for _ in 0..2 {
        let bytes = send.encode(&long).unwrap();
        assert_eq!(bytes[0], 6);
        assert_eq!(receive.decode(&bytes).unwrap(), long);
    }
    for n in 0..16_385 {
        let text = Value::from(n.to_string());
        let bytes = send.encode(&text).unwrap();
        assert_eq!(receive.decode(&bytes).unwrap(), text);
    }
    assert_eq!(send.encode(&json!("0")).unwrap(), [7, 0]);
    assert_eq!(send.encode(&json!("16383")).unwrap(), [7, 255, 127]);
    assert_eq!(send.encode(&json!("16384")).unwrap()[0], 6);
    assert!(receive.decode(&[7, 128, 128, 1]).is_err());
}

#[test]
fn rejects_bad_tags_sizes_keys_and_numbers() {
    for bytes in [
        &[][..],
        &[10],
        &[0, 0],
        &[3, 128, 0],
        &[3, 128],
        &[3, 255, 255, 255, 255, 255, 255, 255, 255, 255, 2],
        &[4, 255, 255, 255, 255, 255, 255, 255, 255, 255, 1],
        &[6, 1, 255],
        &[7, 0],
        &[9, 1, 0, 0],
        &[9, 2, 6, 1, b'x', 0, 7, 0, 1],
        &[8, 128, 128, 4],
    ] {
        assert!(decode(bytes).is_err(), "{bytes:?}");
    }
    for tag in [6, 7, 8, 9] {
        let bytes = [tag, 255, 255, 255, 255, 255, 255, 255, 255, 255, 1];
        assert!(decode(&bytes).is_err());
    }
    for number in [f64::NAN, f64::INFINITY, f64::NEG_INFINITY] {
        let mut bytes = vec![5];
        bytes.extend(number.to_le_bytes());
        assert!(decode(&bytes).is_err());
    }
}

#[test]
fn every_limit_applies_before_expansion() {
    let mut bytes = [8, 1].repeat(64);
    bytes.push(0);
    assert!(decode(&bytes).is_ok());
    bytes.splice(0..0, [8, 1]);
    assert!(decode(&bytes).is_err());
    assert!(decode(&vec![0; MAX_BYTES + 1]).is_err());
    assert!(encode(&Value::Array(vec![Value::Null; 65_536])).is_err());
    let mut receiver = Decoder::default();
    receiver.decode(&encode(&json!("s".repeat(128))).unwrap()).unwrap();
    let mut expansion = vec![8, 129, 64]; // 8193 copies of 128 bytes
    expansion.extend([7, 0].repeat(8193));
    assert!(receiver.decode(&expansion).is_err());
}

#[test]
fn begin_counts_field_depth_and_bounds_all_wire_tags() {
    let settings = json!({"names": ["", "", "short", "short"]});
    let mut reads = Map::new();
    reads.insert("short".into(), json!([true, false, null, i64::MIN, u64::MAX, -0.0, "x".repeat(129)]));
    let settings_budget = BeginBudget::new(&settings).unwrap();
    let snapshot = settings_budget.with_reads(&reads).unwrap();
    let mut kept = json!({"long": "y".repeat(16_384)});
    let packet = json!([kept, settings, reads]);
    assert!(snapshot.with_keep(&kept).unwrap() >= encode(&packet).unwrap().len());

    kept = Value::Null;
    for _ in 0..63 {
        kept = Value::Array(vec![kept]);
    }
    assert!(snapshot.with_keep(&kept).is_ok());
    reads.insert("deep".into(), kept.clone());
    assert!(settings_budget.with_reads(&reads).is_err());
    let deeper = Value::Array(vec![kept]);
    assert!(encode(&deeper).is_ok());
    assert!(snapshot.with_keep(&deeper).is_err());
}

#[test]
fn arbitrary_bytes_either_fail_or_round_trip() {
    let mut state = 19u32;
    for n in 0..16_384 {
        let mut bytes = vec![0; n % 128];
        for byte in &mut bytes {
            state ^= state << 13;
            state ^= state >> 17;
            state ^= state << 5;
            *byte = state as u8;
        }
        if let Some(first) = bytes.first_mut() {
            *first %= 12;
        }
        if let Ok(value) = decode(&bytes) {
            assert_eq!(decode(&encode(&value).unwrap()).unwrap(), value);
        }
    }
}
