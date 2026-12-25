# Installs Steel. Cargo builds the program. See docs/development.md.
project('steel',
  version: '0.1.0',
  license: 'BSD-2-Clause',
  meson_version: '>= 1.5.0',
)

application_id = 'me.dusansimic.Steel'
i18n = import('i18n')
gnome = import('gnome')

dependency('gtk4', version: '>= 4.22')
dependency('libadwaita-1', version: '>= 1.9')
dependency('libpcsclite')
find_program('blueprint-compiler', 'glib-compile-resources', 'msgfmt')

# The PKCS#11 module of the browser support. Steel copies it to the home
# directory of the user. `mise run module` builds it; the Flatpak builds it in
# its own step, into the same directory.
module_dir = get_option('libdir') / 'steel'
module = meson.project_source_root() / 'target' / 'module' / host_machine.cpu_family() / 'libsrb-id-pkcs11.so'
if import('fs').is_file(module)
  install_data(module, install_dir: module_dir, install_mode: 'rwxr-xr-x')
endif

subdir('app')
subdir('data')
subdir('po')

# The licence of Steel and the notices of all software that is in it. Flatpak
# wants them in the directory with the application ID.
install_data('LICENSE', 'THIRD_PARTY.md', 'data/licences.txt',
  install_dir: get_option('datadir') / 'licenses' / 'me.dusansimic.Steel')

gnome.post_install(
  gtk_update_icon_cache: true,
  update_desktop_database: true,
)
