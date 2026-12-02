use liblivephoto::{Input,MotionPhoto,ParseOptions};
fn main()->Result<(),Box<dyn std::error::Error>> {
 let path=std::env::args().nth(1).ok_or("fixture required")?;
 let bytes=std::fs::read(path)?;
 let model=MotionPhoto::probe(Input::SingleFile(&bytes),ParseOptions::strict())?;
 let parsed=MotionPhoto::parse(Input::SingleFile(&bytes),ParseOptions::strict())?;
 assert_eq!(model,parsed.asset().clone());
 let mut extracted=Vec::new();parsed.extract(parsed.motion_video(),&mut extracted)?;
 assert_eq!(extracted,parsed.motion_video_bytes()?);
 parsed.validate()?;
 for file in std::env::args().skip(2) {
  let bytes=std::fs::read(file)?;
  let descriptions=liblivephoto::inspect_video_sample_descriptions(&bytes)?;
  let aac=descriptions.into_iter().find_map(|d|d.audio.and_then(|a|a.aac)).ok_or("AAC declaration missing")?;
  // Existing read-side field names/types and an extensible destructuring pattern
  // compile from a genuinely separate workspace. Full old struct literals are
  // source incompatible with the two fields added in round3; see the handoff.
  let liblivephoto::AacConfiguration{object_type,sample_rate,channels,raw,..}=aac;
  assert_eq!((object_type,sample_rate,channels),(2,48000,Some(2)));
  assert!(!raw.is_empty());
 }
 println!("external consumer: probe, parse, extract, validate passed");Ok(())
}
