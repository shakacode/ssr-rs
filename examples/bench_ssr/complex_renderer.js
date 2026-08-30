// Complex renderer that won't be detected as a simple template
// Uses function calls and string operations — exercises V8's JIT
module.exports.render = function({url, jsonData, hydrationData}) {
    var items = JSON.parse(jsonData);
    var html = '<!DOCTYPE html><html><head><meta charset="utf-8"><title>Complex SSR</title></head><body>';
    html += '<div id="app">';
    html += '<h1>' + (items.title || 'Page') + '</h1>';
    html += '<nav><a href="' + url.path + '">Home</a></nav>';
    if (items.items && items.items.length > 0) {
        html += '<ul>';
        for (var i = 0; i < items.items.length; i++) {
            html += '<li class="item-' + i + '">' + items.items[i] + '</li>';
        }
        html += '</ul>';
    }
    if (items.nested) {
        html += '<section>';
        html += '<span>' + items.nested.a + '</span>';
        html += '<span>' + items.nested.b + '</span>';
        html += '<span>' + items.nested.c + '</span>';
        html += '</section>';
    }
    html += '</div>';
    html += '<script>window.__DATA__=' + hydrationData + '</script>';
    html += '</body></html>';
    return html;
};
