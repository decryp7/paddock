use paddock_ipc::endpoint::PipeName;

pub fn serve(access: &paddock_ipc::Access) {
    let _held = PipeName::claim(r"\\.\pipe\a-service", access);
}
