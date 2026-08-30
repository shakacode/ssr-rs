module.exports.render = function({url, jsonData, hydrationData}) {
    return '<div data-path="' + url.path + '">' + jsonData + '</div>';
};
