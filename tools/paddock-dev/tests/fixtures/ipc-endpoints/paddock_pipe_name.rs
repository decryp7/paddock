use paddock_ipc::endpoint::{Access, PipeName};

fn serve(access: &Access) {
    let _ = PipeName::claim(r"\\.\pipe\example", access);
}
