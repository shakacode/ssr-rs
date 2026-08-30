function escapeHtml(str) {
    return String(str)
        .replace(/&/g, '&amp;')
        .replace(/</g, '&lt;')
        .replace(/>/g, '&gt;')
        .replace(/"/g, '&quot;')
        .replace(/'/g, '&#x27;');
}

module.exports.render = function({url, jsonData, hydrationData}) {
    return '<div data-path="' + escapeHtml(url.path) + '">' + escapeHtml(jsonData) + '</div>';
};
