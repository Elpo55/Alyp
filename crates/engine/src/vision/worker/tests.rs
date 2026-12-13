use super::super::Vision;
use super::*;
use crate::{frame::Frame, test_support};

fn worker_options(provider: Provider) -> Result<Options> {
    let executable = std::env::var_os("ALYP_TEST_APP")
        .map(PathBuf::from)
        .unwrap_or_else(|| {
            std::env::current_exe()
                .unwrap()
                .parent()
                .unwrap()
                .parent()
                .unwrap()
                .join("Alyp.exe")
        });
    let runtime = test_support::runtime()?;
    let mut options = Options::new(
        test_support::source().join("assets/models"),
        &runtime,
        &Settings::default(),
        provider,
    );
    options.worker = Some(Launch {
        executable,
        cancel: Cancel::default(),
    });
    Ok(options)
}

#[test]
fn shares_only_the_bounded_input_and_releases_the_mapping() -> Result<()> {
    let id = Uuid::new_v4();
    assert!(Buffer::open(id, false).is_err());
    let mut producer = Buffer::open(id, true)?;
    assert!(Buffer::open(id, true).is_err());
    let mut consumer = Buffer::open(id, false)?;
    let input = vec![37; MAP.0 * MAP.1 * 3];
    let mut output = vec![0; input.len()];
    producer.send(&input)?;
    consumer.receive(&mut output)?;
    assert!(input == output);
    output.push(1);
    assert!(consumer.send(&output).is_err());
    assert!(producer.receive(&mut output).is_err());
    consumer.send(b"done")?;
    producer.receive(&mut output[..4])?;
    assert_eq!(&output[..4], b"done");
    drop(producer);
    drop(consumer);
    assert!(Buffer::open(id, false).is_err());
    Ok(())
}

#[test]
#[ignore = "requires cargo xtask test"]
fn in_process_and_isolated_inference_agree_across_views_and_reloads() -> Result<()> {
    let frame = test_support::training()?;
    let inputs = [
        frame.view(Rect {
            x: 21,
            y: 7,
            w: 1388,
            h: 902,
        }),
        frame.resize(1280, 720),
        Frame::bgr(640, 384, vec![0; 640 * 384 * 3])?,
        frame,
    ];
    for provider in [Provider::Cpu, Provider::DirectML] {
        if provider == Provider::DirectML && !test_support::test_directml() {
            continue;
        }
        let mut options = worker_options(provider)?;
        let mut isolated = Vision::open(options.clone(), false, true)?;
        options.worker = None;
        let mut local = Vision::open(options, false, true)?;
        assert_eq!(local.entity_model(), isolated.entity_model());
        assert_eq!(isolated.terrain_model(), None);
        for (i, image) in inputs.iter().enumerate() {
            let at = Some(i as f64);
            let (objects, map) = local.analyze(image, 0.3, true, at)?;
            let (remote, output) = isolated.analyze(image, 0.3, true, at)?;
            assert_eq!(objects, remote);
            assert!(map.map(|t| t.data) == output.map(|t| t.data));
            assert_eq!(local.objective_model(), isolated.objective_model());
            assert_eq!(local.terrain_model(), isolated.terrain_model());
        }
        isolated.release(true);
        local.release(true);
        assert_eq!(isolated.terrain_model(), local.terrain_model());
        isolated.prepare_battle()?;
        local.prepare_battle()?;
        assert!(isolated.terrain_model().is_some());
        let (objects, map) = local.analyze(&inputs[0], 0.8, false, None)?;
        let (remote, output) = isolated.analyze(&inputs[0], 0.8, false, None)?;
        assert_eq!(objects, remote);
        assert!(map.unwrap().data == output.unwrap().data);
    }
    Ok(())
}

#[test]
#[ignore = "requires cargo xtask test"]
fn crashed_inference_worker_retries_the_current_frame_locally() -> Result<()> {
    let options = worker_options(Provider::Cpu)?;
    let worker = options.worker.as_ref().unwrap();
    let mut remote = Remote::start(&options, worker)?;
    let mut local = options.clone();
    local.worker = None;
    let mut vision = Vision::open(local.clone(), true, false)?;
    let frame = test_support::training()?;
    let next = frame.resize(1280, 720);
    let mut input = Input::default();
    input.view =
        crate::frame::Resize::default().letterbox(&frame, &mut input.bytes, POSE.0, POSE.1);
    assert!(remote.pose([&input; 2], 0.3, true, false)?.complete);
    remote.lines.child.kill()?;
    remote.lines.child.wait()?;
    vision.options = options;
    vision.inference = Some(Box::new(remote));
    let (objects, mask) = vision.analyze(&next, 0.3, true, Some(1.0))?;
    assert!(vision.options.worker.is_none());
    local.provider = vision.provider();
    local.packed = local.provider == Provider::DirectML;
    let mut reference = Vision::open(local, false, true)?;
    let (expected, terrain) = reference.analyze(&next, 0.3, true, Some(1.0))?;
    assert_eq!(objects, expected);
    assert!(mask.unwrap().data == terrain.unwrap().data);
    Ok(())
}
