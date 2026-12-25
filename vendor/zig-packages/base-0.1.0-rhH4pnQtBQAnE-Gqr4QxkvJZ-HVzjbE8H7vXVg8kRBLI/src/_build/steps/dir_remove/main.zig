const std = @import("std");

pub fn main(init: std.process.Init) !void {
    const io = init.io;

    var args = init.minimal.args.iterate();
    _ = args.skip();
    const path = args.next() orelse return error.MissingDirPath;

    const cwd: std.Io.Dir = .cwd();
    cwd.deleteTree(io, path) catch |err| {
        std.log.err("recursively deleting dir {s}: {t}", .{ path, err });
        return err;
    };
}
