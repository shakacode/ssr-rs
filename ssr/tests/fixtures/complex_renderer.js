module.exports.render = function({url, jsonData}) {
    var data = JSON.parse(jsonData);
    var html = '<ul>';
    for (var i = 0; i < data.items.length; i++) {
        html += '<li>' + data.items[i] + '</li>';
    }
    html += '</ul>';
    return html;
};
