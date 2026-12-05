# Run a workflow that calls another workflow

Run the shipped Greet workflow with a supplied name. Greet calls Shout and displays its uppercased greeting.

## Sub-features

- `greet-text` supplies the name as a field and prints the Display result.
- `greet-json` supplies the same name as JSON and includes the result and status in JSON.
- `greet-child` checks that the Shout workflow saved via `--with` can be listed from a separate process.

## How to get to it (user POV)

- In a terminal, run `minicoder-cli run docs/examples/cli/greet.json --with docs/examples/cli/shout.json --set name=CI`.
- Supply the same name with `--input '{"name":"CI"}' --json` for structured output.
- Use `minicoder-cli list` with the same data directory to see the saved child workflow.

## Driving it with scripts/greet

Preconditions: a debug MiniCoder CLI and the repository's Greet and Shout examples.

- Run `.agents/skills/verify-minicoder/scripts/greet /absolute/path/to/minicoder-cli`. Doctor must find an empty store.
- The first run must exit 0 and print `HELLO, CI!`. The second must exit 0 and report `succeeded` with a single Display output titled `Greeting` and the same value.
- A new CLI process running `list` must show `cli-shout` named `Shout`. This checks persistence through a user command.

## Gotchas

- Keep both invocations on the same disposable data directory so the second run can resolve the child workflow saved by the first.
- Keep stderr separate from stdout. The progress and run summary are on stderr.
- The standalone Greet JSON runs from its file. The documented saved workflow in this recipe is Shout.
