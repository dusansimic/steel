const std = @import("std");

const LazyPath = std.Build.LazyPath;
const Step = std.Build.Step;

pub const exe_name = "paths_copy";

pub const PathsCopy = struct {
    b: *std.Build,
    exe: *std.Build.Step.Compile,
    wf: *std.Build.Step.WriteFile,

    pub const Cfg = struct {
        dep_base: ?*std.Build.Dependency = null,
        wf: *std.Build.Step.WriteFile,
    };

    pub fn create(b: *std.Build, cfg: Cfg) PathsCopy {
        const dep = cfg.dep_base orelse b.dependency("base", .{});

        return .{
            .b = b,
            .exe = dep.artifact(exe_name),
            .wf = cfg.wf,
        };
    }

    pub fn add(pc: PathsCopy, path: LazyPath, sub_path: []const u8) *Step {
        const run = pc.b.addRunArtifact(pc.exe);
        run.addFileArg2(path, .{});
        run.addDirectoryArg2(pc.wf.getDirectory(), .{});
        run.addArg(sub_path);

        run.step.dependOn(&pc.wf.step);

        return &run.step;
    }

    pub fn build(b: *std.Build) void {
        b.installArtifact(b.addExecutable(.{
            .name = exe_name,
            .root_module = b.createModule(.{
                .root_source_file = b.path(
                    "src/_build/steps/path_copy/main.zig",
                ),
                .target = b.resolveTargetQuery(.{}),
            }),
        }));
    }
};
