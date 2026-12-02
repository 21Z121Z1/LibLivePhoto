mod common;

use std::ops::ControlFlow;

use liblivephoto::{Input, MediaTime};
use liblivephoto_bridge::{exact_time, inspect, Phase};

#[test]
fn cancellation_stops_at_the_requested_phase_without_returning_resources() {
    let phases = [
        Phase::Parse,
        Phase::Validate,
        Phase::Extract,
        Phase::Complete,
    ];
    for count in 1..=24 {
        let movie = common::many_frame_movie(count, 1);
        let still = common::jpeg(&common::xmp(movie.len(), i64::from(count - 1) * 1000, ""));
        let sample = [still.clone(), movie.clone()].concat();
        for stopped_at in 0..phases.len() {
            let mut seen = Vec::new();
            let result = inspect(Input::SingleFile(&sample), |phase| {
                seen.push(phase);
                if phase == phases[stopped_at] {
                    ControlFlow::Break(())
                } else {
                    ControlFlow::Continue(())
                }
            });
            assert_eq!(seen, phases[..=stopped_at]);
            assert_eq!(result.err().unwrap().code(), "cancelled");
        }
        let mut seen = Vec::new();
        let complete = inspect(Input::SingleFile(&sample), |phase| {
            seen.push(phase);
            ControlFlow::Continue(())
        })
        .unwrap();
        assert_eq!(seen, phases);
        assert_eq!(complete.still_bytes(), still);
        assert_eq!(complete.movie_bytes(), movie);
    }
}

#[test]
fn exact_time_json_preserves_signed_integer_limits_and_adjacent_large_ticks() {
    for anchor in [i64::MIN + 63, -(1 << 53), 1 << 53, i64::MAX] {
        for offset in 0..64 {
            let ticks = anchor - offset;
            let scale = (offset + 1) as u32;
            let json = exact_time(MediaTime::new(ticks, scale).unwrap());
            assert_eq!(
                json["value"].as_str().unwrap().parse::<i64>().unwrap(),
                ticks
            );
            assert_eq!(json["timescale"].as_u64(), Some(u64::from(scale)));
        }
    }
}
