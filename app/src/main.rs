fn main() -> gtk::glib::ExitCode {
    steel::run(&std::env::args().collect::<Vec<_>>())
}
