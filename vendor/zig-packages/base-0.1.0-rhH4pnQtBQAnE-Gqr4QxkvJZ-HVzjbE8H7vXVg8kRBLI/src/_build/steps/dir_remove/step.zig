const std = @import("std");

const LazyPath = std.Build.LazyPath;
const Step = std.Build.Step;

pub const exe_name = "dir_remove";

pub const Cfg = struct {
    dep_base: ?*std.Build.Dependency = null,
    path: LazyPath,
};

pub fn create(b: *std.Build, cfg: Cfg) *Step {
    const dep = cfg.dep_base orelse b.dependency("base", .{});
    const run = b.addRunArtifact(dep.artifact(exe_name));
    run.addDirectoryArg2(cfg.path, .{});

    return &run.step;
}

pub fn build(b: *std.Build) void {
    b.installArtifact(b.addExecutable(.{
        .name = exe_name,
        .root_module = b.createModule(.{
            .root_source_file = b.path(
                "src/_build/steps/dir_remove/main.zig",
            ),
            .target = b.resolveTargetQuery(.{}),
        }),
    }));
}
