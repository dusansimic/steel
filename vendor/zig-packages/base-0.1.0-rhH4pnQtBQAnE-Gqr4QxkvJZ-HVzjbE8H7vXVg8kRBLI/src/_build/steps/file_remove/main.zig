const std = @import("std");

pub fn main(init: std.process.Init) !void {
    const io = init.io;

    var args = init.minimal.args.iterate();
    _ = args.skip();
    const path = args.next() orelse return error.MissingDirPath;

    const cwd: std.Io.Dir = .cwd();
    cwd.deleteFile(io, path) catch |err| switch (err) {
        error.FileNotFound => {},
        else => {
            std.log.err("deleting file {s}: {t}", .{ path, err });
            return err;
        },
    };
}
