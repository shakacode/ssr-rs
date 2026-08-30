function escapeHtml(str) {
    return String(str)
        .replace(/&/g, '&amp;')
        .replace(/</g, '&lt;')
        .replace(/>/g, '&gt;')
        .replace(/"/g, '&quot;')
        .replace(/'/g, '&#x27;');
}

module.exports.render = function({url, jsonData}) {
    var data = JSON.parse(jsonData);
    var html = '<ul>';
    for (var i = 0; i < data.items.length; i++) {
        html += '<li>' + escapeHtml(data.items[i]) + '</li>';
    }
    html += '</ul>';
    return html;
};
