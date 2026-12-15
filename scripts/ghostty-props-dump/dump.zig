//! Dumps Ghostty's compiled property table, the one the printer reads, as a range-encoded
//! golden: a header line, then (LEB128 run length, u16 little-endian word) pairs covering
//! every code point from U+0000 to U+10FFFF. Aborts when the compiled table and a direct
//! uucode lookup disagree anywhere.

const std = @import("std");
const build_options = @import("build_options");
const props_uucode = @import("props_uucode.zig");
const table = @import("props_table.zig").table;

const code_points = 0x110000;

/// Appends `value` as an unsigned LEB128 varint.
fn putVarint(alloc: std.mem.Allocator, body: *std.ArrayList(u8), value: u32) !void {
    var v = value;
    while (v >= 0x80) {
        try body.append(alloc, @as(u8, @truncate(v)) | 0x80);
        v >>= 7;
    }
    try body.append(alloc, @as(u8, @truncate(v)));
}

/// Appends one finished run: its length, then its word.
fn putRun(alloc: std.mem.Allocator, body: *std.ArrayList(u8), len: u32, word: u16) !void {
    try putVarint(alloc, body, len);
    try body.append(alloc, @as(u8, @truncate(word)));
    try body.append(alloc, @as(u8, @truncate(word >> 8)));
}

pub fn main(init: std.process.Init) !void {
    const alloc = init.arena.allocator();

    var body: std.ArrayList(u8) = .empty;
    var run_len: u32 = 0;
    var run_word: u16 = 0;
    for (0..code_points) |i| {
        const cp: u21 = @intCast(i);
        const word: u16 = @bitCast(table.get(cp));
        const direct: u16 = @bitCast(props_uucode.get(cp));
        if (word != direct) {
            std.debug.print("compiled table and uucode disagree at U+{X:0>4}: {x} versus {x}\n", .{ cp, word, direct });
            return error.TableMismatch;
        }
        if (run_len != 0 and word == run_word) {
            run_len += 1;
            continue;
        }
        if (run_len != 0) try putRun(alloc, &body, run_len, run_word);
        run_len = 1;
        run_word = word;
    }
    try putRun(alloc, &body, run_len, run_word);

    var digest: [std.crypto.hash.sha2.Sha256.digest_length]u8 = undefined;
    std.crypto.hash.sha2.Sha256.hash(body.items, &digest, .{});
    const hex = std.fmt.bytesToHex(digest, .lower);

    var buf: [4096]u8 = undefined;
    var stdout = std.Io.File.stdout().writer(init.io, &buf);
    try stdout.interface.print(
        "# ghostty-props v1 source=ghostty ghostty={s} uucode={s} ucd={s} body-sha256={s}\n",
        .{ build_options.ghostty_commit, build_options.uucode_package, build_options.ucd_version, hex[0..] },
    );
    try stdout.interface.writeAll(body.items);
    try stdout.interface.flush();
}
