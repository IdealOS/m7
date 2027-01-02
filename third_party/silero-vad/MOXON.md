# Silero VAD, which tells speech from other sound

speechd splits what the microphone hears into utterances with it
(`crates/speechd/src/hearing.rs`), built into it, so a device whose voices are
already installed needs nothing more. `silero_vad.onnx` is the file sherpa-onnx
publishes for its runtime, unchanged, as fetched on 2027-01-01 from
<https://github.com/k2-fsa/sherpa-onnx/releases/download/asr-models/silero_vad.onnx>.
Its SHA-256 is `9e2449e1087496d8d4caba907f23e0bd3f78d91fa552479bb9c23ac09cbb1fd6`.
MIT (`LICENSE`, from <https://github.com/snakers4/silero-vad>).
