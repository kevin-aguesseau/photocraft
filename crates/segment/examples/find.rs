//! Try SAM 3 on a picture: `cargo run --release -p photocraft-segment --features sam3 --example find -- MODEL_DIR picture.ppm out-prefix "a name" …`.
//! Writes the picture with what was found tinted red (`out-prefix-N.ppm`) and says how long it took.

fn main() -> Result<(), Box<dyn std::error::Error>> {
    Ok(run()?)
}

#[cfg(not(feature = "sam3"))]
fn run() -> Result<(), String> {
    Err("build it with --features sam3".into())
}

#[cfg(feature = "sam3")]
fn run() -> Result<(), String> {
    use photocraft_segment::{Finder as _, GRID, Picture, sam3::Sam3};
    use std::ops::ControlFlow;

    let args: Vec<String> = std::env::args().skip(1).collect();
    let [dir, picture, out, names @ ..] = args.as_slice() else { return Err("usage: find MODEL_DIR picture.ppm out-prefix NAME…".into()) };
    let ppm = std::fs::read(picture).map_err(|e| e.to_string())?;
    let mut words = Vec::new();
    let mut at = 0;
    while words.len() < 4 {
        let end = at + ppm[at..].iter().position(u8::is_ascii_whitespace).ok_or("not a P6 file")?;
        words.push(String::from_utf8_lossy(&ppm[at..end]).into_owned());
        at = end + 1;
    }
    let (width, height): (usize, usize) = (words[1].parse().map_err(|_| "width")?, words[2].parse().map_err(|_| "height")?);
    let picture = Picture { width, height, rgb: ppm[at..].to_vec() };
    let sam = Sam3::new(vec![dir.into()]);
    for (n, name) in names.iter().enumerate() {
        let (start, last) = (std::time::Instant::now(), std::cell::Cell::new(None));
        let watch = |stage, f| {
            if last.replace(Some(stage)) != Some(stage) {
                println!("  {stage:?} from {:.2}s ({f:.2})", start.elapsed().as_secs_f32());
            }
            ControlFlow::Continue(())
        };
        let found = sam.find(&picture, &[name], &watch).map_err(|e| format!("{e:?}"))?.remove(0);
        println!("{name}: {} found in {:.2}s", found.len(), start.elapsed().as_secs_f32());
        let mut tinted = picture.rgb.clone();
        for f in &found {
            println!("  {:.2} {:?}", f.score, f.extent());
            for (i, px) in tinted.as_chunks_mut::<3>().0.iter_mut().enumerate() {
                let (x, y) = (i % width * GRID / width, i / width * GRID / height);
                if f.logits[y * GRID + x] > 0.0 {
                    px[0] = px[0] / 2 + 127;
                }
            }
        }
        let mut file = format!("P6\n{width} {height}\n255\n").into_bytes();
        file.extend(tinted);
        std::fs::write(format!("{out}-{n}.ppm"), file).map_err(|e| e.to_string())?;
    }
    Ok(())
}
