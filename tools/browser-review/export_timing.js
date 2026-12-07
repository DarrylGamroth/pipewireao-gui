// Observe the existing download and egui paint path. All times are real wall-clock milliseconds.
(() => {
    const clock = () => performance.timeOrigin + performance.now();
    const timing = { frames: [], paints: [], longTasks: [], release: null, blob: null,
                     clicked: null, revoked: null, workerCreated: null, firstWorkerRequest: null };
    window.exportTiming = timing;
    window.Worker = class extends Worker {
        constructor(url, options) {
            super(url, options);
            if (new URL(url, document.baseURI).pathname.endsWith('/fits-export-worker.js')) {
                timing.workerCreated = clock();
                this.addEventListener('message', ({data}) => {
                    if (data === 'next' && timing.firstWorkerRequest === null) {
                        timing.firstWorkerRequest = clock();
                    }
                });
            }
        }
    };
    function frame() {
        timing.frames.push(clock());
        requestAnimationFrame(frame);
    }
    requestAnimationFrame(frame);
    // egui_glow starts an actual canvas paint by clearing the colour buffer.
    for (const type of [window.WebGLRenderingContext, window.WebGL2RenderingContext]) {
        if (!type) continue;
        const clear = type.prototype.clear;
        type.prototype.clear = function (mask) {
            if (this.canvas.id === 'gui' && (mask & this.COLOR_BUFFER_BIT)) timing.paints.push(clock());
            return clear.call(this, mask);
        };
    }
    new PerformanceObserver(list => {
        for (const entry of list.getEntries()) {
            timing.longTasks.push([performance.timeOrigin + entry.startTime, entry.duration]);
        }
    }).observe({ type: 'longtask' });
    document.addEventListener('pointerup', () => { timing.release = clock(); }, true);
    let downloadUrl;
    const create = URL.createObjectURL;
    URL.createObjectURL = function (object) {
        const url = create.call(this, object);
        if (object.type === 'application/fits') {
            downloadUrl = url;
            timing.blob = clock();
        }
        return url;
    };
    const revoke = URL.revokeObjectURL;
    URL.revokeObjectURL = function (url) {
        const result = revoke.call(this, url);
        if (url === downloadUrl) timing.revoked = clock();
        return result;
    };
    const click = HTMLAnchorElement.prototype.click;
    HTMLAnchorElement.prototype.click = function () {
        if (downloadUrl && this.href === downloadUrl) timing.clicked = clock();
        return click.call(this);
    };
})();
