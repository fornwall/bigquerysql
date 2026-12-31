pub(crate) fn on_the_parser_stack_budget(body: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(bigquerysql::REQUIRED_STACK_SIZE)
        .spawn(body)
        .expect("a thread of the parser's stack budget spawns")
        .join()
        .expect("the parser test thread panicked; see its assertion failure");
}
