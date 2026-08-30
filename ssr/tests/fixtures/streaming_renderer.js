module.exports.render = function({url, jsonData, hydrationData}) {
    if (typeof __sendChunk === 'function') {
        __sendChunk('<div>');
        __sendChunk(jsonData);
        __sendChunk('</div>');
        return '<div>' + jsonData + '</div>';
    }
    return '<div>' + jsonData + '</div>';
};
