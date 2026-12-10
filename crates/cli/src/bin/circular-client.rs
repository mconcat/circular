
const PROGRAM: &str = "circular-client";

fn usage() -> String {
    circular_transport::owner_local_usage(
        PROGRAM,
        "Circular owner-local protocol test client",
        "(--daemon | --pipeline <hex>)",
        "--daemon",
        &[
            ("--daemon", "Select the daemon target"),
            (
                "--pipeline <hex>",
                "Select a pipeline by its 64 lowercase hex digits",
            ),
        ],
    )
}

fn main() -> std::process::ExitCode {
    match circular_transport::OwnerLocalInvocation::from_env() {
        circular_transport::OwnerLocalInvocation::Help => {
            print!("{}", usage());
            std::process::ExitCode::SUCCESS
        }
        circular_transport::OwnerLocalInvocation::Version => {
            print!("{}", circular_transport::owner_local_version(PROGRAM));
            std::process::ExitCode::SUCCESS
        }
        circular_transport::OwnerLocalInvocation::Arguments(arguments) => platform::run(arguments),
    }
}

#[cfg(any(target_vendor = "apple", target_os = "linux"))]
mod platform {
    use circular_protocol::INITIAL_PROTOCOL_VERSION;
    use circular_protocol::session_payload::SessionRole;
    use circular_transport::{DaemonArguments, DaemonArgumentsError, Exit, current_effective_user};
    use cli::owner_local_client::{ClientError, endpoint_of, establish};
    use std::path::PathBuf;
    use std::process::ExitCode;

    const PROBE_CORRELATION: u32 = 0x0102_0304;

    pub fn run(raw_arguments: Vec<std::ffi::OsString>) -> ExitCode {
        let mut state_args = Vec::new();
        let mut target = None;
        let mut args = raw_arguments.into_iter();
        while let Some(arg) = args.next() {
            let next = if arg == "--daemon" {
                Some(circular_protocol::SessionTarget::Daemon)
            } else if arg == "--pipeline" {
                let Some(value) = args.next().and_then(|v| v.into_string().ok()) else {
                    return fail(
                        Exit::FixRequest,
                        "--pipeline requires 64 lowercase hex digits",
                    );
                };
                if value.len() != 64
                    || !value
                        .bytes()
                        .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
                {
                    return fail(
                        Exit::FixRequest,
                        "--pipeline requires 64 lowercase hex digits",
                    );
                }
                let mut project = [0; 32];
                for (index, byte) in project.iter_mut().enumerate() {
                    *byte = u8::from_str_radix(&value[index * 2..index * 2 + 2], 16)
                        .expect("validated hex");
                }
                Some(circular_protocol::SessionTarget::Pipeline(project))
            } else {
                state_args.push(arg);
                None
            };
            if let Some(next) = next {
                if target.replace(next).is_some() {
                    return fail(Exit::FixRequest, "choose exactly one session target");
                }
            }
        }
        let Some(target) = target else {
            return fail(Exit::FixRequest, "choose --daemon or --pipeline <hex>");
        };
        let arguments = match DaemonArguments::parse(state_args) {
            Ok(arguments) => arguments,
            Err(error) => return fail(Exit::FixRequest, &argument_diagnostic(&error)),
        };

        let Some(home) = std::env::var_os("HOME").map(PathBuf::from) else {
            return fail(
                Exit::ChooseLocation,
                "HOME is not set. Cannot validate the state directory without your home directory.",
            );
        };

        let accepted = match arguments.accept_state_directory(&home, current_effective_user()) {
            Ok(accepted) => accepted,
            Err(rejection) => return fail(Exit::ChooseLocation, &rejection.to_string()),
        };

        let spec = match endpoint_of(accepted.path()) {
            Ok(spec) => spec,
            Err(error) => return fail(Exit::ChooseLocation, &error.to_string()),
        };

        match establish(
            target,
            &spec,
            INITIAL_PROTOCOL_VERSION,
            0,
            &[SessionRole::Reader],
            PROBE_CORRELATION,
        ) {
            Ok(observed) => {
                eprintln!(
                    "circular-client: session established at {}. Reply {:?}, correlation {}, payload {} bytes",
                    spec.socket_path().display(),
                    observed.verb,
                    observed.correlation,
                    observed.payload_length
                );
                ExitCode::from(Exit::None.tag())
            }
            Err(error) => fail(client_exit_code(&error), &error.to_string()),
        }
    }

    fn client_exit_code(error: &ClientError) -> Exit {
        match error {
            ClientError::Socket(_)
            | ClientError::Session(_)
            | ClientError::Hello(circular_transport::OwnerLocalHelloError::Session(_)) => {
                Exit::ChooseLocation
            }
            ClientError::UnexpectedResponse
            | ClientError::Hello(circular_transport::OwnerLocalHelloError::Body(_))
            | ClientError::Hello(circular_transport::OwnerLocalHelloError::UnexpectedAnswer {
                ..
            }) => Exit::Failed,
        }
    }

    fn argument_diagnostic(error: &DaemonArgumentsError) -> String {
        error.to_string()
    }

    fn fail(code: Exit, message: &str) -> ExitCode {
        eprintln!("circular-client: {message}");
        ExitCode::from(code.tag())
    }
}

#[cfg(not(any(target_vendor = "apple", target_os = "linux")))]
mod platform {
    use circular_transport::Exit;
    use std::process::ExitCode;

    pub fn run(_arguments: Vec<std::ffi::OsString>) -> ExitCode {
        eprintln!(
            "circular-client: OwnerLocal endpoints are unavailable on this platform. The supported target is Apple Silicon macOS."
        );
        ExitCode::from(Exit::ChooseLocation.tag())
    }
}
