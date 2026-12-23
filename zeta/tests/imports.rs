//! What the system loads with every start of the shell.
#![cfg(all(windows, target_env = "msvc"))]

/// The libraries in a table of a 64-bit image: `width` bytes for each, with
/// the address of the name at `name`.
fn libraries(image: &[u8], table: usize, width: usize, name: usize) -> Vec<String> {
    let word = |at: usize| u32::from_le_bytes(image[at..at + 4].try_into().unwrap()) as usize;
    let half = |at: usize| u16::from_le_bytes(image[at..at + 2].try_into().unwrap()) as usize;
    let header = word(0x3c);
    let optional = header + 24;
    let sections = optional + half(header + 20);
    let offset = |address: usize| {
        (0..half(header + 6))
            .map(|i| sections + 40 * i)
            .find_map(|s| {
                let start = word(s + 12);
                (start..start + word(s + 16))
                    .contains(&address)
                    .then(|| address - start + word(s + 20))
            })
            .unwrap()
    };
    let first = offset(word(optional + 112 + 8 * table));
    (first..)
        .step_by(width)
        .map(|entry| word(entry + name))
        .take_while(|&address| address != 0)
        .map(|address| {
            let text = &image[offset(address)..];
            let end = text.iter().position(|&b| b == 0).unwrap();
            String::from_utf8_lossy(&text[..end]).to_lowercase()
        })
        .collect()
}

#[test]
fn the_sockets_library_waits_for_a_connection() {
    let image = std::fs::read(env!("CARGO_BIN_EXE_zeta")).unwrap();
    let at_start = libraries(&image, 1, 20, 12);
    let later = libraries(&image, 13, 32, 4);
    assert!(at_start.contains(&"kernel32.dll".into()), "{at_start:?}");
    assert!(!at_start.contains(&"ws2_32.dll".into()), "{at_start:?}");
    assert_eq!(later, ["ws2_32.dll"]);
}
