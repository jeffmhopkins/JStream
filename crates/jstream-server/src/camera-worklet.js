// The camera page's microphone tap (ADR-0283): hands each block of the first channel's
// samples to the page, which sends them to JStream as 16-bit PCM.
class JstreamCapture extends AudioWorkletProcessor {
  process(inputs) {
    const input = inputs[0];
    if (input && input[0]) {
      this.port.postMessage(input[0].slice(0));
    }
    return true;
  }
}
registerProcessor("jstream-capture", JstreamCapture);
