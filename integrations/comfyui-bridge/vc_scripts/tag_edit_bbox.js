// tag_edit_bbox.js: turn the selected objects into @ai-edit regions for the ComfyUI bridge.
//
// Run it from File > Scripts > Other Script… (or `engine.execute script.run {path}`) with one or more
// objects selected. For each object it asks for an edit instruction, draws an unfilled magenta box
// over the object's bounds on the "@ai-edit" layer (made on top, non-printing, when missing), and
// stores the instruction in the box's note (Attributes panel) and name. The selected art itself is
// left as it is. Every box is drawn in one undo step.
//
// Uses only engine commands through vc.run, so coordinates are page points with y down, as in
// document.inspect.

(function () {
  var doc = vc.run('document.inspect', { depth: 1 });
  var selection = doc.selection || [];
  if (!selection.length) {
    alert('Select the objects whose areas should be edited, then run this script again.');
    return;
  }

  // Find (or make) the @ai-edit layer.
  var layerId = null;
  var layers = doc.layers || [];
  for (var i = 0; i < layers.length; i++) {
    if (String(layers[i].name).toLowerCase().indexOf('@ai-edit') === 0) {
      layerId = layers[i].id;
      break;
    }
  }

  vc.run('edit.undoGroup.begin', { label: 'Tag AI Edit Regions' });
  try {
    if (layerId === null) {
      layerId = vc.run('layer.new', { name: '@ai-edit', top: true, printable: false, color: '#ff00ff' }).id;
    }
    var made = [];
    for (var j = 0; j < selection.length; j++) {
      var node = vc.run('document.node', { id: selection[j], summary: true, depth: 0 });
      var b = node.bounds;
      if (!b || b.width <= 0 || b.height <= 0) continue;
      var ask = prompt('Edit instruction for region ' + (made.length + 1) + ' (' + node.name + '):', '', 'AI Edit Region');
      if (ask === null) break; // Cancel stops; the boxes drawn so far stay.
      var box = vc.run('shape.rectangle', { x: b.x, y: b.y, width: b.width, height: b.height, onLayer: layerId }).id;
      vc.run('paint.setFill', { ids: [box], none: true });
      vc.run('paint.setStroke', { ids: [box], color: '#ff00ff' });
      if (ask) {
        vc.run('attributes.set', { ids: [box], note: ask });
        vc.run('layer.setProps', { id: box, name: ask.length > 60 ? ask.slice(0, 57) + '...' : ask });
      }
      made.push(box);
    }
    if (made.length) vc.run('select.set', { ids: made });
  } finally {
    vc.run('edit.undoGroup.end', {});
  }
})();
