// The encoder owns its Wasm heap for one export. Pass a Blob back so the page
// can start the download without copying encoded bytes into its own heap.
async function encode(description, size, read) {
    const worker = new Worker(new URL("fits-export-worker.js", document.baseURI), {
        type: "module", name: "FITS export"
    });
    let timer;
    try {
        return await new Promise((resolve, reject) => {
            timer = setTimeout(() => reject(new Error("FITS encoder timed out")), 120_000);
            worker.onmessage = ({data}) => {
                try {
                    if (data === "next") {
                        const chunk = read();
                        if (chunk.length) worker.postMessage(chunk, [chunk.buffer]);
                        else worker.postMessage(null);
                    } else if (data instanceof Blob) {
                        resolve(data);
                    } else {
                        reject(new Error(data?.error || "Invalid FITS encoder reply"));
                    }
                } catch (error) {
                    reject(error);
                }
            };
            worker.onerror = event => {
                event.preventDefault();
                reject(new Error(event.message || "Could not load the FITS encoder"));
            };
            worker.onmessageerror = () => reject(new Error("Could not receive the encoded FITS file"));

            // Only the description borrows Wasm memory during this call.
            const descriptor = description.slice();
            worker.postMessage({description: descriptor, size}, [descriptor.buffer]);
        });
    } finally {
        clearTimeout(timer);
        worker.terminate();
    }
}

export async function downloadFits(description, size, read, filename) {
    return downloadBlob(await encode(description, size, read), filename);
}

export async function downloadText(text, filename) {
    return downloadBlob(new Blob([text], {type: "text/plain;charset=utf-8"}), filename);
}

async function downloadBlob(blob, filename) {
    const url = URL.createObjectURL(blob);
    try {
        const link = document.createElement("a");
        link.hidden = true;
        link.href = url;
        link.download = filename;
        document.body.appendChild(link);
        try {
            link.click();
        } finally {
            link.remove();
        }
        // Give the browser time to admit the download before revoking its URL.
        await new Promise(resolve => setTimeout(resolve, 1000));
    } finally {
        URL.revokeObjectURL(url);
    }
}
