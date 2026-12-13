#![cfg_attr(windows, windows_subsystem = "windows")]

use anyhow::{Context, Result, bail, ensure};
use monty::{MontyRun, RunProgress};
use monty_types::{
    CompileOptions, DateTimeSource, MontyObject as Object, NameLookupResult, ObjectRef, OsPolicy,
    PrintWriter, ResourceLimits, ResourceTracker, SleepMode,
};
use serde_json::{Value, json};
use std::io::{BufRead, Read, Write};
use std::time::Duration;

#[global_allocator]
static ALLOC: monty_alloc::LimitedAllocator = monty_alloc::LimitedAllocator;

const LIMIT: usize = 4 * 1024 * 1024;
const MAX_STATE: usize = 64 * 1024;
const NAMES: [&str; 18] = [
    "width",
    "brawler",
    "brawlers_info",
    "player_data",
    "walls",
    "bushes",
    "persistent_data",
    "last_movement",
    "last_movement_change_time",
    "enemy_brawler_data",
    "teammate_data",
    "enemy_spawnable_data",
    "teammate_spawnable_data",
    "ignored_spawnable_data",
    "is_super_ready",
    "is_hypercharge_ready",
    "is_gadget_ready",
    "gas_counts",
];
const ACTIONS: [&str; 6] = [
    "attack",
    "hold",
    "release",
    "super",
    "gadget",
    "hypercharge",
];

fn value(v: &Value) -> Object {
    use monty_types::unstable::{MontyGraph, MontyNode as Node, NodeId, object_from_graph};

    fn append(graph: &mut MontyGraph, v: &Value) -> NodeId {
        let node = match v {
            Value::Null => Node::None,
            Value::Number(n) => n
                .as_i64()
                .map(Node::Int)
                .unwrap_or_else(|| Node::Float(n.as_f64().unwrap())),
            Value::Bool(v) => Node::Bool(*v),
            Value::String(s) => Node::String(s.clone()),
            Value::Array(items) => Node::List(items.iter().map(|v| append(graph, v)).collect()),
            Value::Object(pairs) => Node::Dict(
                pairs
                    .iter()
                    .map(|(key, v)| {
                        let k = graph.push(Node::String(key.clone()));
                        (k, append(graph, v))
                    })
                    .collect(),
            ),
        };
        graph.push(node)
    }

    let mut graph = MontyGraph::new();
    let root = append(&mut graph, v);
    object_from_graph(graph, root).unwrap()
}

fn finite(v: ObjectRef<'_>) -> Result<f64> {
    v.as_float()
        .filter(|n| n.is_finite())
        .context("Expected a finite number")
}

fn state_limit(v: ObjectRef<'_>, depth: u8, remaining: &mut usize) -> Result<()> {
    ensure!(depth <= 64, "Playstyle state is nested too deeply");
    let bytes = match v.type_name() {
        "dict" => {
            for (k, v) in v.pairs().context("Invalid dictionary")? {
                ensure!(
                    matches!(k.type_name(), "str" | "int" | "bool" | "float" | "NoneType"),
                    "Invalid state key"
                );
                state_limit(k, depth + 1, remaining)?;
                state_limit(v, depth + 1, remaining)?;
            }
            2
        }
        "list" | "tuple" => {
            for item in v.items().context("Invalid sequence")? {
                state_limit(item, depth + 1, remaining)?;
            }
            2
        }
        "str" => serde_json::to_string(v.as_str().unwrap())?.len(),
        "float" => finite(v)?.to_string().len(),
        "int" => v.as_int().context("Invalid integer")?.to_string().len(),
        "bool" | "NoneType" => 4,
        _ => bail!("Invalid persistent data"),
    };
    *remaining = remaining
        .checked_sub(bytes + 1)
        .context("Playstyle state exceeds 64 KiB")?;
    Ok(())
}

struct Program {
    run: MontyRun,
    state: Object,
    walls: Object,
    bushes: Object,
    movement: [f64; 2],
    changed: f64,
}

impl Program {
    fn new(source: &str) -> Result<Self> {
        ensure!(
            source.len() <= MAX_STATE && !source.trim().is_empty(),
            "Invalid playstyle length"
        );
        let code = format!(
            "{}\n{}\n(movement, actions, persistent_data)",
            include_str!("helpers.pyla"),
            source
        );
        let run = MontyRun::new(
            code,
            "style.pyla",
            NAMES.map(String::from).into(),
            CompileOptions::default(),
        )
        .map_err(|e| anyhow::anyhow!("{e}"))?;
        Ok(Self {
            run,
            state: value(&json!({"time_since_holding_attack":null})),
            walls: Object::list([]),
            bushes: Object::list([]),
            movement: [0.; 2],
            changed: 0.,
        })
    }

    fn execute(
        &mut self,
        context: &Value,
        mut gas: impl FnMut(f64, f64) -> Result<Value>,
    ) -> Result<Value> {
        let now = context["now"].as_f64().context("Missing time")?;
        if let Some(terrain) = context.get("terrain") {
            self.walls = value(&terrain["walls"]);
            self.bushes = value(&terrain["bushes"]);
        }
        let inputs = NAMES
            .iter()
            .map(|&name| match name {
                "walls" => self.walls.clone(),
                "bushes" => self.bushes.clone(),
                "persistent_data" => self.state.clone(),
                "last_movement" => Object::tuple(self.movement.map(Object::float)),
                "last_movement_change_time" => Object::float(self.changed),
                "gas_counts" => Object::function("gas_counts", None),
                _ => value(&context[name]),
            })
            .collect();
        let tracker = ResourceTracker::new(
            ResourceLimits::default()
                .max_memory(LIMIT)
                .max_feed_duration(Duration::from_millis(50))
                .max_recursion_depth(64)
                .max_suspensions(128)
                .max_total_sleep(Duration::ZERO),
        );
        let micros = (now * 1e6).round_ties_even() as i64;
        let policy = OsPolicy {
            sleep: SleepMode::Zero,
            datetime: DateTimeSource::Fixed {
                unix_seconds: micros.div_euclid(1_000_000),
                microsecond: micros.rem_euclid(1_000_000) as u32,
            },
            ..Default::default()
        };
        let mut step =
            self.run
                .clone()
                .with_os_policy(policy)
                .start(inputs, tracker, PrintWriter::Disabled);
        for _ in 0..=128 {
            step = match step.map_err(|e| anyhow::anyhow!("{e}"))? {
                RunProgress::Complete(result) => return self.output(result, now),
                RunProgress::NameLookup(call) => {
                    call.resume(NameLookupResult::Undefined, PrintWriter::Disabled)
                }
                RunProgress::FunctionCall(call) if call.function_name == "gas_counts" => {
                    let a = finite(call.args.arg(0).context("Missing gas threshold")?)?;
                    let b = finite(call.args.arg(1).context("Missing gas radius")?)?;
                    call.resume(value(&gas(a, b)?), PrintWriter::Disabled)
                }
                _ => bail!("Playstyle requested an unsupported operation"),
            };
        }
        bail!("Too many playstyle requests")
    }

    fn output(&mut self, out: Object, now: f64) -> Result<Value> {
        let parts = out.as_ref().items().context("Invalid output")?;
        let [movement, actions, state] = parts.as_slice() else {
            bail!("Invalid output")
        };
        let coords = movement.items().context("Invalid movement")?;
        let [x, y] = coords.as_slice() else {
            bail!("Invalid movement")
        };
        let movement = [finite(*x)?, finite(*y)?];
        ensure!(actions.type_name() == "list", "Invalid playstyle actions");
        let list = actions.items().unwrap();
        ensure!(list.len() <= 128, "Too many playstyle actions");
        let actions = list
            .iter()
            .map(|a| {
                a.as_str()
                    .filter(|s| ACTIONS.contains(s))
                    .context("Unknown combat action")
            })
            .collect::<Result<Vec<_>>>()?;
        ensure!(state.type_name() == "dict", "Invalid persistent data");
        state_limit(*state, 0, &mut { MAX_STATE })?;
        if movement != self.movement {
            self.changed = now;
            self.movement = movement;
        }
        self.state = (*state).to_owned();
        Ok(json!({"movement":movement,"actions":actions}))
    }
}

fn read(input: &mut impl BufRead) -> Result<Option<Value>> {
    let mut line = String::new();
    if input.take(1024 * 1024).read_line(&mut line)? == 0 {
        return Ok(None);
    }
    ensure!(line.ends_with('\n'), "Invalid playstyle request");
    Ok(Some(serde_json::from_str(&line)?))
}

fn send(out: &mut impl Write, body: &Value) -> Result<()> {
    serde_json::to_writer(&mut *out, body)?;
    out.write_all(b"\n")?;
    Ok(out.flush()?)
}

fn run(input: &mut impl BufRead, out: &mut impl Write) -> Result<()> {
    let Some(source) = read(input)? else {
        return Ok(());
    };
    monty_alloc::set_hard_limit(Some(32 * 1024 * 1024)).map_err(anyhow::Error::msg)?;
    let mut program = Program::new(source.as_str().context("Missing script")?)?;
    drop(source);
    monty_alloc::set_hard_limit(monty_types::memory_limit_with_headroom(Some(LIMIT), false))
        .map_err(anyhow::Error::msg)?;
    send(out, &Value::Bool(true))?;
    while let Some(context) = read(input)? {
        let result = program.execute(&context, |threshold, radius| {
            send(out, &json!({"gas":[threshold,radius]}))?;
            read(input)?.context("Missing gas sample")
        })?;
        send(out, &result)?;
    }
    Ok(())
}

fn main() {
    let mut out = std::io::stdout().lock();
    if let Err(e) = run(&mut std::io::stdin().lock(), &mut out) {
        let _ = send(
            &mut out,
            &json!({"error":e.to_string().chars().take(400).collect::<String>()}),
        );
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    fn context() -> Value {
        json!({"now":42.5,"width":1920,"enemy_brawler_data":[],"enemy_spawnable_data":[]})
    }

    #[test]
    fn script_inputs_preserve_json_types() {
        let data = json!([null, true, false, -42, 2.25, "é", {"nested": [7, []]}]);
        assert_eq!(
            value(&data),
            Object::list([
                Object::none(),
                Object::bool(true),
                Object::bool(false),
                Object::int(-42),
                Object::float(2.25),
                Object::string("é"),
                Object::dict([(
                    Object::string("nested"),
                    Object::list([Object::int(7), Object::list([])])
                )])
            ])
        );
    }

    #[test]
    fn state_clock_and_gas() {
        let mut script = Program::new(
            "persistent_data['count'] = persistent_data.get('count', 0) + 1\n\
             movement = (persistent_data['count'], time_now())\n\
             if is_there_poison_gas(player_data)['left']: use_super()",
        )
        .unwrap();
        for n in 1..=3 {
            let result = script
                .execute(&context(), |threshold, radius| {
                    assert_eq!((threshold, radius), (7000., 1.5));
                    Ok(json!({"left":12}))
                })
                .unwrap();
            assert_eq!(
                result,
                json!({"movement":[n as f64,42.5],"actions":["super"]})
            );
        }
    }

    #[test]
    fn terrain_is_reused_and_script_edits_do_not_leak() -> Result<()> {
        let mut script = Program::new("movement = (len(walls), len(bushes))\nwalls.clear()")?;
        let mut frame = context();
        frame["terrain"] = json!({"walls":[[1,2,3,4]],"bushes":[[0,0,1,1],[4,4,5,5]]});
        for input in [frame, context()] {
            let result = script.execute(&input, |_, _| unreachable!())?;
            assert_eq!(result["movement"], json!([1., 2.]));
        }
        let mut empty = context();
        empty["terrain"] = json!({"walls":[],"bushes":[]});
        let result = script.execute(&empty, |_, _| unreachable!())?;
        assert_eq!(result["movement"], json!([0., 0.]));
        Ok(())
    }

    #[test]
    fn rejects_bad_outputs() {
        for script in [
            "actions=['wrong']",
            "movement=(float('inf'),0)",
            "persistent_data=[]",
            "persistent_data['x']=persistent_data",
        ] {
            assert!(
                Program::new(script)
                    .unwrap()
                    .execute(&context(), |_, _| unreachable!())
                    .is_err()
            );
        }
    }
}
