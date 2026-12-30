//! Generates PE icon resources from the bundled ICO for the Windows executable.

use std::fmt::Write as _;
use std::path::PathBuf;

pub fn generate() {
    let icon = include_bytes!("assets/icon/icon.ico");
    assert_eq!(&icon[..4], &[0, 0, 1, 0], "Windows icon must be an ICO");
    let count = usize::from(u16::from_le_bytes([icon[4], icon[5]]));
    let (entries, _) = icon[6..6 + count * 16].as_chunks::<16>();
    let manifest_dir = std::env::var("CARGO_MANIFEST_DIR").unwrap();
    let icon_path = format!("{}/assets/icon/icon.ico", manifest_dir.replace('\\', "/"));

    // Relative offsets point to subdirectories (high bit set) or to data entries.
    // Absolute resource data addresses are emitted as image-relative relocations.
    let mut asm = String::from(".section .rsrc,\"dr\"\n.p2align 2\n");
    directory(&mut asm, ".Licon_root", 2);
    asm.push_str(
        ".long 3, .Licon_frames-.Licon_root+0x80000000\n\
         .long 14, .Licon_group-.Licon_root+0x80000000\n",
    );

    directory(&mut asm, ".Licon_frames", count);
    for id in 1..=count {
        writeln!(asm, ".long {id}, .Licon_lang{id}-.Licon_root+0x80000000").unwrap();
    }
    directory(&mut asm, ".Licon_group", 1);
    asm.push_str(".long 1, .Licon_lang0-.Licon_root+0x80000000\n");

    for id in 0..=count {
        directory(&mut asm, &format!(".Licon_lang{id}"), 1);
        writeln!(asm, ".long 0, .Licon_data{id}-.Licon_root").unwrap();
    }

    let group_size = 6 + count * 14;
    writeln!(
        asm,
        ".Licon_data0:\n.rva .Licon_group_bytes\n.long {group_size},0,0"
    )
    .unwrap();
    for (index, entry) in entries.iter().enumerate() {
        let id = index + 1;
        let size = u32::from_le_bytes(entry[8..12].try_into().unwrap());
        let start = u32::from_le_bytes(entry[12..16].try_into().unwrap());
        writeln!(
            asm,
            ".Licon_data{id}:\n.rva .Licon_png{id}\n.long {size},0,0\n\
             .Licon_png{id}:\n.incbin {icon_path:?}, {start}, {size}\n.p2align 2"
        )
        .unwrap();
    }

    // The icon group uses each ICO directory entry with an ID in place of its file offset.
    writeln!(asm, ".Licon_group_bytes:\n.incbin {icon_path:?}, 0, 6").unwrap();
    for index in 0..count {
        let start = 6 + index * 16;
        let id = index + 1;
        writeln!(asm, ".incbin {icon_path:?}, {start}, 12\n.short {id}").unwrap();
    }
    asm.push_str(".p2align 2\n");

    let out_dir = PathBuf::from(std::env::var_os("OUT_DIR").unwrap());
    std::fs::write(out_dir.join("windows_icon.s"), asm).unwrap();
}

fn directory(asm: &mut String, label: &str, count: usize) {
    writeln!(asm, "{label}:\n.long 0,0\n.short 0,0,0,{count}").unwrap();
}
