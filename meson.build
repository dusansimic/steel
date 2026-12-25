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

subdir('app')
subdir('data')
subdir('po')

install_data('LICENSE', 'THIRD_PARTY.md',
  install_dir: get_option('datadir') / 'licenses' / meson.project_name())

gnome.post_install(
  gtk_update_icon_cache: true,
  update_desktop_database: true,
)
