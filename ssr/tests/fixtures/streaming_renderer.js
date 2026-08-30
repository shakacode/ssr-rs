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
        __sendChunk('<div>');
        __sendChunk(escapedData);
        __sendChunk('</div>');
        return '<div>' + escapedData + '</div>';
    }
    return '<div>' + escapedData + '</div>';
};
