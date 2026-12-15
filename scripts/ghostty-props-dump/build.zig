//! Builds Ghostty's Unicode property table from the pinned uucode package, exactly as
//! Ghostty's own build does (`src/build/UnicodeTables.zig`), and dumps it with `dump.zig`.

const std = @import("std");

pub fn build(b: *std.Build) void {
    const commit = b.option(
        []const u8,
        "ghostty_commit",
        "commit of the Ghostty checkout the copied files were taken from",
    ) orelse @panic("pass -Dghostty_commit=<sha>");
    const ucd_version = b.option(
        []const u8,
        "ucd_version",
        "Unicode version of the pinned uucode package",
    ) orelse @panic("pass -Ducd_version=<x.y.z>");

    const uucode_tables = b.dependency("uucode", .{
        .build_config_path = b.path("uucode_config.zig"),
    }).namedLazyPath("tables.zig");
    const uucode_mod = b.dependency("uucode", .{
        .tables_path = uucode_tables,
        .build_config_path = b.path("uucode_config.zig"),
    }).module("uucode");

    // The generator Ghostty runs at build time; its stdout is the compiled table.
    const gen = b.addExecutable(.{
        .name = "props-unigen",
        .root_module = b.createModule(.{
            .root_source_file = b.path("props_uucode.zig"),
            .target = b.graph.host,
            .strip = false,
            .omit_frame_pointer = false,
            .unwind_tables = .sync,
        }),
        .use_llvm = true,
    });
    gen.root_module.addImport("uucode", uucode_mod);
    const gen_run = b.addRunArtifact(gen);
    const wf = b.addWriteFiles();
    const generated = wf.addCopyFile(gen_run.captureStdOut(.{}), "props.zig");

    const options = b.addOptions();
    options.addOption([]const u8, "ghostty_commit", commit);
    options.addOption([]const u8, "uucode_package", "uucode-0.2.0-ZZjBPm6FVgBcY-79AHV8ckQj86z0JwOyVyj89VeZrEiv");
    options.addOption([]const u8, "ucd_version", ucd_version);

    const dump = b.addExecutable(.{
        .name = "props-dump",
        .root_module = b.createModule(.{
            .root_source_file = b.path("dump.zig"),
            .target = b.graph.host,
        }),
        .use_llvm = true,
    });
    dump.root_module.addImport("uucode", uucode_mod);
    dump.root_module.addOptions("build_options", options);
    dump.root_module.addAnonymousImport("unicode_tables", .{ .root_source_file = generated });
    b.installArtifact(dump);
}
