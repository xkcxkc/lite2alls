use std::env;
use std::fs;
use std::path::{Path, PathBuf};

// Minimal pure-Rust x86_64 COFF .rsrc generator (no windres.exe required).
// Embeds:
//   - RT_ICON (3) + RT_GROUP_ICON (14, ID 1) from assets/lite2alls.ico
//   - RT_RCDATA (10, ID 101) from assets/lite2alls_tray.ico
//   - RT_MANIFEST (24, ID 1) from assets/app.manifest

const RT_ICON: u32 = 3;
const RT_RCDATA: u32 = 10;
const RT_GROUP_ICON: u32 = 14;
const RT_MANIFEST: u32 = 24;

const IMAGE_FILE_MACHINE_AMD64: u16 = 0x8664;
const IMAGE_SCN_CNT_INITIALIZED_DATA: u32 = 0x0000_0040;
const IMAGE_SCN_MEM_READ: u32 = 0x4000_0000;
const IMAGE_REL_AMD64_ADDR32NB: u16 = 0x0003;
const IMAGE_SYM_CLASS_STATIC: u8 = 3;

struct ResItem {
    id: u32,
    data: Vec<u8>,
}

struct ResTypeGroup {
    type_id: u32,
    items: Vec<ResItem>,
}

fn align4(buf: &mut Vec<u8>) {
    while buf.len() % 4 != 0 {
        buf.push(0);
    }
}

fn parse_ico(ico_bytes: &[u8]) -> (Vec<ResItem>, Vec<u8>) {
    if ico_bytes.len() < 6 {
        return (Vec::new(), Vec::new());
    }
    let reserved = u16::from_le_bytes([ico_bytes[0], ico_bytes[1]]);
    let ico_type = u16::from_le_bytes([ico_bytes[2], ico_bytes[3]]);
    let count = u16::from_le_bytes([ico_bytes[4], ico_bytes[5]]) as usize;
    if reserved != 0 || ico_type != 1 || count == 0 || ico_bytes.len() < 6 + count * 16 {
        return (Vec::new(), Vec::new());
    }

    let mut icons = Vec::with_capacity(count);
    let mut grp = Vec::with_capacity(6 + count * 14);
    grp.extend_from_slice(&ico_bytes[0..6]);

    for i in 0..count {
        let entry_off = 6 + i * 16;
        let entry = &ico_bytes[entry_off..entry_off + 16];
        let bytes_in_res = u32::from_le_bytes([entry[8], entry[9], entry[10], entry[11]]) as usize;
        let img_off = u32::from_le_bytes([entry[12], entry[13], entry[14], entry[15]]) as usize;
        if img_off + bytes_in_res > ico_bytes.len() {
            continue;
        }
        let id = (icons.len() + 1) as u32;
        icons.push(ResItem {
            id,
            data: ico_bytes[img_off..img_off + bytes_in_res].to_vec(),
        });
        grp.extend_from_slice(&entry[0..12]);
        grp.extend_from_slice(&(id as u16).to_le_bytes());
    }
    let valid_count = icons.len() as u16;
    grp[4..6].copy_from_slice(&valid_count.to_le_bytes());
    (icons, grp)
}

fn write_dir_header(buf: &mut Vec<u8>, id_entries: u16) {
    buf.extend_from_slice(&0u32.to_le_bytes()); // Characteristics
    buf.extend_from_slice(&0u32.to_le_bytes()); // TimeDateStamp
    buf.extend_from_slice(&0u16.to_le_bytes()); // MajorVersion
    buf.extend_from_slice(&0u16.to_le_bytes()); // MinorVersion
    buf.extend_from_slice(&0u16.to_le_bytes()); // NumberOfNamedEntries
    buf.extend_from_slice(&id_entries.to_le_bytes()); // NumberOfIdEntries
}

fn build_rsrc_coff(mut groups: Vec<ResTypeGroup>) -> Vec<u8> {
    groups.sort_by_key(|g| g.type_id);
    for g in &mut groups {
        g.items.sort_by_key(|i| i.id);
    }

    let mut rsrc: Vec<u8> = Vec::new();
    let mut relocs: Vec<(u32, u32, u16)> = Vec::new(); // (virtual_addr, sym_idx, type)

    // Level 1: Root type directory
    let l1_pos = rsrc.len();
    write_dir_header(&mut rsrc, groups.len() as u16);
    let mut l1_entries = Vec::with_capacity(groups.len());
    for g in &groups {
        let entry_pos = rsrc.len();
        rsrc.extend_from_slice(&g.type_id.to_le_bytes());
        rsrc.extend_from_slice(&0u32.to_le_bytes()); // patched later
        l1_entries.push(entry_pos);
    }
    let _ = l1_pos;

    // Level 2: Name/ID directories
    let mut l2_entries: Vec<(usize, usize)> = Vec::new(); // (gi, entry_pos)
    for (gi, g) in groups.iter().enumerate() {
        align4(&mut rsrc);
        let dir_off = rsrc.len() as u32;
        let patch_at = l1_entries[gi] + 4;
        let val = 0x8000_0000u32 | dir_off;
        rsrc[patch_at..patch_at + 4].copy_from_slice(&val.to_le_bytes());

        write_dir_header(&mut rsrc, g.items.len() as u16);
        for item in &g.items {
            let entry_pos = rsrc.len();
            rsrc.extend_from_slice(&item.id.to_le_bytes());
            rsrc.extend_from_slice(&0u32.to_le_bytes());
            l2_entries.push((gi, entry_pos));
        }
    }

    // Level 3: Language directories (0x0409 / neutral 0)
    let mut data_entries: Vec<(usize, usize, usize)> = Vec::new(); // (gi, ii, data_entry_pos)
    let mut per_group_idx = vec![0usize; groups.len()];
    for (gi, l2_entry_pos) in l2_entries {
        let ii = per_group_idx[gi];
        per_group_idx[gi] += 1;

        align4(&mut rsrc);
        let l3_off = rsrc.len() as u32;
        let patch_at = l2_entry_pos + 4;
        let val = 0x8000_0000u32 | l3_off;
        rsrc[patch_at..patch_at + 4].copy_from_slice(&val.to_le_bytes());

        write_dir_header(&mut rsrc, 1);
        rsrc.extend_from_slice(&0x0000u32.to_le_bytes()); // Language Neutral
        let l3_entry_offset_pos = rsrc.len();
        rsrc.extend_from_slice(&0u32.to_le_bytes()); // patched to data entry

        align4(&mut rsrc);
        let data_entry_pos = rsrc.len();
        rsrc[l3_entry_offset_pos..l3_entry_offset_pos + 4]
            .copy_from_slice(&(data_entry_pos as u32).to_le_bytes());

        // IMAGE_RESOURCE_DATA_ENTRY (16 bytes)
        let data_size = groups[gi].items[ii].data.len() as u32;
        rsrc.extend_from_slice(&0u32.to_le_bytes()); // OffsetToData (relocated!)
        rsrc.extend_from_slice(&data_size.to_le_bytes());
        rsrc.extend_from_slice(&0u32.to_le_bytes()); // CodePage
        rsrc.extend_from_slice(&0u32.to_le_bytes()); // Reserved
        data_entries.push((gi, ii, data_entry_pos));
    }

    // Raw payloads
    for (gi, ii, de_pos) in data_entries {
        align4(&mut rsrc);
        let payload_off = rsrc.len() as u32;
        rsrc[de_pos..de_pos + 4].copy_from_slice(&payload_off.to_le_bytes());
        relocs.push((de_pos as u32, 0, IMAGE_REL_AMD64_ADDR32NB));
        rsrc.extend_from_slice(&groups[gi].items[ii].data);
    }
    align4(&mut rsrc);

    // Build COFF object file
    // Layout: FileHeader (20) + SectionHeader (40) + rsrc data + relocs (10*N) + symtab (18*1) + strtab (4)
    let raw_data_ptr = 20u32 + 40u32;
    let raw_data_size = rsrc.len() as u32;
    let reloc_ptr = raw_data_ptr + raw_data_size;
    let num_relocs = relocs.len() as u16;
    let symtab_ptr = reloc_ptr + (num_relocs as u32) * 10;

    let mut obj = Vec::with_capacity(symtab_ptr as usize + 22);
    // IMAGE_FILE_HEADER
    obj.extend_from_slice(&IMAGE_FILE_MACHINE_AMD64.to_le_bytes());
    obj.extend_from_slice(&1u16.to_le_bytes()); // NumberOfSections
    obj.extend_from_slice(&0u32.to_le_bytes()); // TimeDateStamp
    obj.extend_from_slice(&symtab_ptr.to_le_bytes());
    obj.extend_from_slice(&1u32.to_le_bytes()); // NumberOfSymbols
    obj.extend_from_slice(&0u16.to_le_bytes()); // SizeOfOptionalHeader
    obj.extend_from_slice(&0u16.to_le_bytes()); // Characteristics

    // IMAGE_SECTION_HEADER (.rsrc)
    let mut name = [0u8; 8];
    name[..5].copy_from_slice(b".rsrc");
    obj.extend_from_slice(&name);
    obj.extend_from_slice(&0u32.to_le_bytes()); // VirtualSize
    obj.extend_from_slice(&0u32.to_le_bytes()); // VirtualAddress
    obj.extend_from_slice(&raw_data_size.to_le_bytes());
    obj.extend_from_slice(&raw_data_ptr.to_le_bytes());
    obj.extend_from_slice(&reloc_ptr.to_le_bytes());
    obj.extend_from_slice(&0u32.to_le_bytes()); // PointerToLinenumbers
    obj.extend_from_slice(&num_relocs.to_le_bytes());
    obj.extend_from_slice(&0u16.to_le_bytes()); // NumberOfLinenumbers
    obj.extend_from_slice(&(IMAGE_SCN_CNT_INITIALIZED_DATA | IMAGE_SCN_MEM_READ).to_le_bytes());

    // Raw section bytes
    obj.extend_from_slice(&rsrc);

    // Relocations
    for (va, sym_idx, rtype) in relocs {
        obj.extend_from_slice(&va.to_le_bytes());
        obj.extend_from_slice(&sym_idx.to_le_bytes());
        obj.extend_from_slice(&rtype.to_le_bytes());
    }

    // Symbol table (single symbol: .rsrc section start)
    obj.extend_from_slice(&name);
    obj.extend_from_slice(&0u32.to_le_bytes()); // Value
    obj.extend_from_slice(&1i16.to_le_bytes()); // SectionNumber (1-based)
    obj.extend_from_slice(&0u16.to_le_bytes()); // Type
    obj.push(IMAGE_SYM_CLASS_STATIC);
    obj.push(0); // NumberOfAuxSymbols

    // Empty string table (size = 4)
    obj.extend_from_slice(&4u32.to_le_bytes());

    obj
}

fn main() {
    let manifest_dir = PathBuf::from(env::var("CARGO_MANIFEST_DIR").unwrap());
    let assets_dir = manifest_dir.join("assets");
    let target_os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    if target_os != "windows" {
        return;
    }

    let ico_path = assets_dir.join("lite2alls.ico");
    let tray_path = assets_dir.join("lite2alls_tray.ico");
    let manifest_path = assets_dir.join("app.manifest");

    for p in [&ico_path, &tray_path, &manifest_path] {
        println!("cargo:rerun-if-changed={}", p.display());
    }

    let mut groups = Vec::new();
    if let Ok(ico_bytes) = fs::read(&ico_path) {
        let (icons, grp) = parse_ico(&ico_bytes);
        if !icons.is_empty() {
            groups.push(ResTypeGroup {
                type_id: RT_ICON,
                items: icons,
            });
            groups.push(ResTypeGroup {
                type_id: RT_GROUP_ICON,
                items: vec![ResItem { id: 1, data: grp }],
            });
        }
    }
    if let Ok(tray_bytes) = fs::read(&tray_path) {
        groups.push(ResTypeGroup {
            type_id: RT_RCDATA,
            items: vec![ResItem { id: 101, data: tray_bytes }],
        });
    }
    if let Ok(manifest_bytes) = fs::read(&manifest_path) {
        groups.push(ResTypeGroup {
            type_id: RT_MANIFEST,
            items: vec![ResItem {
                id: 1,
                data: manifest_bytes,
            }],
        });
    }

    if !groups.is_empty() {
        let out_dir = PathBuf::from(env::var("OUT_DIR").unwrap());
        let obj_path = out_dir.join("lite2alls_res.o");
        let coff = build_rsrc_coff(groups);
        fs::write(&obj_path, coff).expect("write COFF .rsrc object");
        println!("cargo:rustc-link-arg-bins={}", obj_path.display());
    }
    let _ = Path::new("");
}
