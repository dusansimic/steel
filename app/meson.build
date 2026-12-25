# The build script of the crate compiles the UI files and the resources.
custom_target('steel',
  output: 'steel',
  command: [
    find_program('../build-aux/cargo-build.sh'),
    meson.project_source_root(),
    meson.project_build_root() / 'cargo',
    get_option('buildtype') == 'debug' ? 'dev' : 'release',
    '@OUTPUT@',
  ],
  env: {
    'STEEL_LOCALEDIR': get_option('prefix') / get_option('localedir'),
    'STEEL_MODULEDIR': get_option('prefix') / module_dir,
  },
  console: true,
  build_always_stale: true,
  install: true,
  install_dir: get_option('bindir'),
)
