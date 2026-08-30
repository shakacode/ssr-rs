function escapeHtml(str) {
    return String(str)
        .replace(/&/g, '&amp;')
        .replace(/</g, '&lt;')
        .replace(/>/g, '&gt;')
        .replace(/"/g, '&quot;')
        .replace(/'/g, '&#x27;');
}

module.exports.render = function({url, jsonData, hydrationData}) {
    var escapedData = escapeHtml(jsonData);
    if (typeof __sendChunk === 'function') {
        // Streaming mode: only use __sendChunk, don't return anything
        __sendChunk('<div>');
        __sendChunk(escapedData);
        __sendChunk('</div>');
    }
    // Non-streaming fallback: return the full document
    return '<div>' + escapedData + '</div>';
};
