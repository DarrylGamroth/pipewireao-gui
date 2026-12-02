import init, { Encoder } from "./fits-encoder.js";

// The page sends one chunk per credit. The last message ends the input.
let encoder;
self.onmessage = async ({data}) => {
    try {
        if (!encoder) {
            await init();
            encoder = new Encoder(data.description, data.size);
        } else if (data === null) {
            self.postMessage(encoder.finish());
            return;
        } else {
            encoder.write(data);
        }
        self.postMessage("next");
    } catch (error) {
        self.postMessage({error: error instanceof Error ? error.message : String(error)});
    }
};
