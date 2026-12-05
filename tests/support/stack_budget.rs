pub(crate) const PARSER_STACK_BUDGET: usize = bigquerysql::REQUIRED_STACK_SIZE;

pub(crate) fn on_the_parser_stack_budget(body: impl FnOnce() + Send + 'static) {
    std::thread::Builder::new()
        .stack_size(PARSER_STACK_BUDGET)
        .spawn(body)
        .expect("a thread of the parser's stack budget spawns")
        .join()
        .expect("the parser test thread panicked; see its assertion failure");
}
