const std = @import("std");

const Allo = std.mem.Allocator;

pub fn main(init: std.process.Init) !void {
    const allo = init.gpa;
    const io = init.io;

    var args = init.minimal.args.iterate();
    _ = args.skip();

    const in = args.next() orelse return error.MissingInputPath;
    const out_root = args.next() orelse return error.MissingOutputDir;
    const out_path = args.next() orelse return error.MissingOutputPath;

    const cwd: std.Io.Dir = .cwd();
    const out_dir = try cwd.openDir(io, out_root, .{});

    const stat = try cwd.statFile(io, in, .{});

    if (stat.kind == .file) cwd.copyFile(in, out_dir, out_path, io, .{
        .make_path = true,
    }) catch |err| {
        std.log.err("copying file {s} to output dir: {t}", .{ in, err });
        return err;
    };

    switch (stat.kind) {
        .directory => {
            const in_dir = try cwd.openDir(io, in, .{ .iterate = true });
            defer in_dir.close(io);

            try copyTree(allo, in_dir, out_path, out_dir);
        },

        .file => cwd.copyFile(in, out_dir, out_path, io, .{
            .make_path = true,
        }) catch |err| {
            std.log.err("copying file {s} to output dir: {t}", .{ in, err });
            return err;
        },
    }
}

fn copyTree(
    allo: Allo,
    io: std.Io,
    src_path: []const u8,
    src: std.Io.Dir,
    dst_path: []const u8,
    dst: std.Io.Dir,
) !void {
    var it = try src.walk(allo);
    defer it.deinit();

    while (it.next(io) catch |err| switch (err) {
        error.Canceled,
        error.OutOfMemory,
        => |e| return e,

        else => |e| return std.log.err(
            "recursively copying dir {s}: {t}",
            .{ src_path, e },
        ),
    }) |entry| switch (entry.kind) {
        .file => {
            src.copyFile(entry.path, dst, entry.path, io, .{
                .make_path = true,
            }) catch |err| {
                std.log.err(
                    "copying file {s} from {s} to {s} in output dir: {t}",
                    .{ entry.path, src_path, dst_path, err },
                );
                return err;
            };
        },
        else => continue,
    };
}
