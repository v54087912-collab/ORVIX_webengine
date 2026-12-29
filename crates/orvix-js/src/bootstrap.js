(function (host) {
    "use strict";

    const nodeCache = new Map();
    const nodeIds = new WeakMap();
    const listeners = new Map(); // key: number (-1 for window, 0 for document, >0 for node) -> Map(type, [{fn, once}])
    const propHandlers = new Map(); // key -> { onclick: fn, ... }
    const timers = new Map(); // id -> { fn, args, interval }
    let activeElementId = -1;
    let lastDispatchError = null;
    let locationOverride = null;
    const mutationObservers = [];
    let mutationNotifyScheduled = false;

    function recordDispatchError(err) {
        const message = err && err.message ? String(err.message) : String(err);
        const stack = err && err.stack ? String(err.stack) : "";
        lastDispatchError = stack && stack.indexOf(message) < 0 ? message + "\n" + stack : (stack || message);
        console.error(lastDispatchError);
    }

    function getListenerBucket(key, create) {
        let map = listeners.get(key);
        if (!map && create) {
            map = new Map();
            listeners.set(key, map);
        }
        return map;
    }

    function addListener(key, type, fn, options) {
        if (typeof fn !== "function" && !(fn && typeof fn.handleEvent === "function")) {
            return;
        }
        const map = getListenerBucket(key, true);
        let list = map.get(type);
        if (!list) {
            list = [];
            map.set(type, list);
        }
        const once = !!(options && typeof options === "object" && options.once);
        if (!list.some((item) => item.fn === fn)) {
            list.push({ fn, once });
        }
    }

    function removeListener(key, type, fn) {
        const map = getListenerBucket(key, false);
        if (!map) return;
        const list = map.get(type);
        if (!list) return;
        const idx = list.findIndex((item) => item.fn === fn);
        if (idx >= 0) list.splice(idx, 1);
    }

    function getPropHandler(key, name) {
        const bag = propHandlers.get(key);
        return bag ? (bag[name] || null) : null;
    }

    function setPropHandler(key, name, fn) {
        let bag = propHandlers.get(key);
        if (!bag) {
            bag = Object.create(null);
            propHandlers.set(key, bag);
        }
        bag[name] = typeof fn === "function" ? fn : null;
    }

    // --- Event / CustomEvent ---
    class Event {
        constructor(type, init) {
            const opts = init && typeof init === "object" ? init : {};
            this.type = String(type);
            this.bubbles = !!opts.bubbles;
            this.cancelable = !!opts.cancelable;
            this.composed = !!opts.composed;
            this.defaultPrevented = false;
            this.target = null;
            this.currentTarget = null;
            this.eventPhase = 0;
            this.timeStamp = Date.now();
            this._stopped = false;
            this._stoppedImmediate = false;
        }
        preventDefault() {
            if (this.cancelable) {
                this.defaultPrevented = true;
            }
        }
        stopPropagation() {
            this._stopped = true;
        }
        stopImmediatePropagation() {
            this._stopped = true;
            this._stoppedImmediate = true;
        }
        initEvent(type, bubbles, cancelable) {
            this.type = String(type);
            this.bubbles = !!bubbles;
            this.cancelable = !!cancelable;
        }
    }

    class CustomEvent extends Event {
        constructor(type, init) {
            super(type, init);
            const opts = init && typeof init === "object" ? init : {};
            this.detail = opts.detail !== undefined ? opts.detail : null;
        }
        initCustomEvent(type, bubbles, cancelable, detail) {
            this.initEvent(type, bubbles, cancelable);
            this.detail = detail !== undefined ? detail : null;
        }
    }

    class PopStateEvent extends Event {
        constructor(type, init) {
            super(type, init);
            const opts = init && typeof init === "object" ? init : {};
            this.state = opts.state !== undefined ? opts.state : null;
        }
    }

    function keyToTarget(key) {
        if (key === -1) return windowObj;
        if (key === 0) return documentObj;
        return wrapNode(key);
    }

    function callSingleListener(target, fn, ev) {
        try {
            if (typeof fn === "function") {
                fn.call(target, ev);
            } else if (fn && typeof fn.handleEvent === "function") {
                fn.handleEvent(ev);
            }
        } catch (err) {
            recordDispatchError(err);
        }
    }

    function runInlineAttr(target, key, attrName, ev) {
        if (key <= 0) return;
        const code = host.getAttr(key, attrName);
        if (code === null || code === undefined || code === "") return;
        try {
            // Execute inline handler in global scope with `this` bound to the element and `event` arg.
            const fn = new Function("event", code);
            const ret = fn.call(target, ev);
            if (ret === false && ev.cancelable) {
                ev.preventDefault();
            }
        } catch (err) {
            recordDispatchError(err);
        }
    }

    function dispatchOnKey(key, ev) {
        const target = keyToTarget(key);
        if (!target) return !ev.defaultPrevented;
        ev.target = target;

        // Build bubble path: [key, parent, ..., document (0), window (-1)]
        const path = [];
        if (key === -1) {
            path.push(-1);
        } else if (key === 0) {
            path.push(0);
            if (ev.bubbles) path.push(-1);
        } else {
            path.push(key);
            if (ev.bubbles) {
                let cur = host.parentNode(key);
                while (cur > 0) {
                    path.push(cur);
                    cur = host.parentNode(cur);
                }
                path.push(0);
                path.push(-1);
            }
        }

        const handlerAttr = "on" + ev.type.toLowerCase();
        for (let i = 0; i < path.length; i++) {
            const curKey = path[i];
            const curTarget = keyToTarget(curKey);
            ev.currentTarget = curTarget;
            ev.eventPhase = i === 0 ? 2 : 3;

            // Property handler (e.g., el.onclick)
            const propFn = getPropHandler(curKey, handlerAttr);
            if (typeof propFn === "function") {
                try {
                    const ret = propFn.call(curTarget, ev);
                    if (ret === false && ev.cancelable) ev.preventDefault();
                } catch (err) {
                    recordDispatchError(err);
                }
                if (ev._stoppedImmediate) break;
            }

            // Inline HTML attribute handler (e.g., onclick="...")
            if (curKey > 0 && (handlerAttr === "onclick" || handlerAttr === "oninput" || handlerAttr === "onchange" || handlerAttr === "onsubmit" || handlerAttr === "onkeydown" || handlerAttr === "onkeyup")) {
                runInlineAttr(curTarget, curKey, handlerAttr, ev);
                if (ev._stoppedImmediate) break;
            }

            // addEventListener callbacks
            const map = getListenerBucket(curKey, false);
            if (map) {
                const list = map.get(ev.type);
                if (list && list.length > 0) {
                    const snapshot = list.slice();
                    for (let j = 0; j < snapshot.length; j++) {
                        const entry = snapshot[j];
                        if (entry.once) {
                            const idx = list.indexOf(entry);
                            if (idx >= 0) list.splice(idx, 1);
                        }
                        callSingleListener(curTarget, entry.fn, ev);
                        if (ev._stoppedImmediate) break;
                    }
                }
            }

            if (ev._stopped || ev._stoppedImmediate) break;
        }

        ev.currentTarget = null;
        ev.eventPhase = 0;
        return !ev.defaultPrevented;
    }

    // --- Style & Dataset Helpers ---
    function camelToKebab(name) {
        return name.replace(/[A-Z]/g, (m) => "-" + m.toLowerCase());
    }

    function kebabToCamel(name) {
        return name.replace(/-([a-z])/g, (_, ch) => ch.toUpperCase());
    }

    function parseStyleMap(cssText) {
        const map = new Map();
        if (!cssText) return map;
        const parts = cssText.split(";");
        for (let i = 0; i < parts.length; i++) {
            const p = parts[i];
            const colon = p.indexOf(":");
            if (colon <= 0) continue;
            const k = p.slice(0, colon).trim().toLowerCase();
            const v = p.slice(colon + 1).trim();
            if (k && v) map.set(k, v);
        }
        return map;
    }

    function serializeStyleMap(map) {
        const out = [];
        map.forEach((v, k) => {
            if (v !== "" && v !== null && v !== undefined) {
                out.push(k + ": " + v);
            }
        });
        return out.join("; ");
    }

    function createStyleProxy(id) {
        const base = {
            get cssText() {
                return host.getAttr(id, "style") || "";
            },
            set cssText(val) {
                if (val === null || val === undefined || String(val).trim() === "") {
                    host.removeAttr(id, "style");
                } else {
                    host.setAttr(id, "style", String(val));
                }
            },
            getPropertyValue(prop) {
                const map = parseStyleMap(host.getAttr(id, "style") || "");
                return map.get(String(prop).trim().toLowerCase()) || "";
            },
            setProperty(prop, val) {
                const k = String(prop).trim().toLowerCase();
                const map = parseStyleMap(host.getAttr(id, "style") || "");
                if (val === null || val === undefined || String(val).trim() === "") {
                    map.delete(k);
                } else {
                    map.set(k, String(val).trim());
                }
                const s = serializeStyleMap(map);
                if (s) host.setAttr(id, "style", s);
                else host.removeAttr(id, "style");
            },
            removeProperty(prop) {
                const k = String(prop).trim().toLowerCase();
                const map = parseStyleMap(host.getAttr(id, "style") || "");
                const prev = map.get(k) || "";
                map.delete(k);
                const s = serializeStyleMap(map);
                if (s) host.setAttr(id, "style", s);
                else host.removeAttr(id, "style");
                return prev;
            },
        };
        return new Proxy(base, {
            get(target, prop) {
                if (typeof prop !== "string" || prop in target) return target[prop];
                const map = parseStyleMap(host.getAttr(id, "style") || "");
                const k = camelToKebab(prop).toLowerCase();
                return map.get(k) || "";
            },
            set(target, prop, value) {
                if (prop === "cssText") {
                    target.cssText = value;
                    return true;
                }
                if (typeof prop !== "string") return false;
                const k = camelToKebab(prop).toLowerCase();
                target.setProperty(k, value);
                return true;
            },
        });
    }

    function createClassList(id) {
        function readClasses() {
            const raw = host.getAttr(id, "class") || "";
            return raw.split(/\s+/).filter((c) => c.length > 0);
        }
        function writeClasses(arr) {
            const oldValue = host.getAttr(id, "class");
            if (arr.length === 0) host.removeAttr(id, "class");
            else host.setAttr(id, "class", arr.join(" "));
            notifyAttributeMutation(id, "class", oldValue);
        }
        return {
            get length() {
                return readClasses().length;
            },
            get value() {
                return host.getAttr(id, "class") || "";
            },
            set value(v) {
                const oldValue = host.getAttr(id, "class");
                host.setAttr(id, "class", String(v));
                notifyAttributeMutation(id, "class", oldValue);
            },
            add(...tokens) {
                const arr = readClasses();
                for (let i = 0; i < tokens.length; i++) {
                    const t = String(tokens[i]).trim();
                    if (t && arr.indexOf(t) === -1) arr.push(t);
                }
                writeClasses(arr);
            },
            remove(...tokens) {
                const removeSet = new Set(tokens.map((t) => String(t).trim()));
                writeClasses(readClasses().filter((c) => !removeSet.has(c)));
            },
            toggle(token, force) {
                const t = String(token).trim();
                const arr = readClasses();
                const idx = arr.indexOf(t);
                const shouldAdd = force === undefined ? idx === -1 : !!force;
                if (shouldAdd && idx === -1) {
                    arr.push(t);
                    writeClasses(arr);
                    return true;
                }
                if (!shouldAdd && idx >= 0) {
                    arr.splice(idx, 1);
                    writeClasses(arr);
                    return false;
                }
                return shouldAdd;
            },
            contains(token) {
                return readClasses().indexOf(String(token).trim()) >= 0;
            },
            replace(oldToken, newToken) {
                const arr = readClasses();
                const idx = arr.indexOf(String(oldToken).trim());
                if (idx < 0) return false;
                arr[idx] = String(newToken).trim();
                writeClasses(arr);
                return true;
            },
            item(i) {
                const idx = Number(i);
                if (!Number.isFinite(idx) || idx < 0) return null;
                const arr = readClasses();
                return idx < arr.length ? arr[idx] : null;
            },
            toString() {
                return host.getAttr(id, "class") || "";
            },
            [Symbol.iterator]() {
                return readClasses()[Symbol.iterator]();
            },
        };
    }

    function datasetAttrName(prop) {
        return "data-" + camelToKebab(prop);
    }

    function listDatasetKeys(id) {
        const keys = [];
        const raw = host.getAttrNames(id);
        if (Array.isArray(raw)) {
            for (let i = 0; i < raw.length; i++) {
                const name = String(raw[i] || "");
                if (name.indexOf("data-") === 0 && name.length > 5) {
                    keys.push(kebabToCamel(name.slice(5)));
                }
            }
        }
        return keys;
    }

    function createDatasetProxy(id) {
        return new Proxy(Object.create(null), {
            get(_, prop) {
                if (prop === Symbol.iterator) return undefined;
                if (typeof prop !== "string") return undefined;
                const val = host.getAttr(id, datasetAttrName(prop));
                return val === null ? undefined : val;
            },
            set(_, prop, value) {
                if (typeof prop !== "string") return false;
                const attr = datasetAttrName(prop);
                const oldValue = host.getAttr(id, attr);
                host.setAttr(id, attr, String(value));
                notifyAttributeMutation(id, attr, oldValue);
                return true;
            },
            deleteProperty(_, prop) {
                if (typeof prop !== "string") return false;
                const attr = datasetAttrName(prop);
                const oldValue = host.getAttr(id, attr);
                host.removeAttr(id, attr);
                notifyAttributeMutation(id, attr, oldValue);
                return true;
            },
            has(_, prop) {
                if (typeof prop !== "string") return false;
                return host.hasAttr(id, datasetAttrName(prop));
            },
            ownKeys() {
                return listDatasetKeys(id);
            },
            getOwnPropertyDescriptor(_, prop) {
                if (typeof prop !== "string") return undefined;
                if (!host.hasAttr(id, datasetAttrName(prop))) return undefined;
                return { configurable: true, enumerable: true, writable: true, value: host.getAttr(id, datasetAttrName(prop)) };
            },
        });
    }

    // --- DOM Nodes ---
    function getNodeId(node) {
        if (!node || typeof node !== "object") return -1;
        const id = nodeIds.get(node);
        return id === undefined ? -1 : id;
    }

    function wrapNode(id) {
        if (id < 0) return null;
        if (id === 0) return documentObj;
        const cached = nodeCache.get(id);
        if (cached) return cached;
        const kind = host.nodeType(id);
        let obj;
        if (kind === 1) {
            obj = new Element(id);
        } else if (kind === 3) {
            obj = new TextNode(id);
        } else if (kind === 11) {
            obj = new ShadowRoot(id);
        } else {
            obj = new CommentNode(id);
        }
        nodeCache.set(id, obj);
        return obj;
    }

    function wrapNodeList(ids) {
        if (!Array.isArray(ids)) return [];
        const out = [];
        for (let i = 0; i < ids.length; i++) {
            const w = wrapNode(ids[i]);
            if (w) out.push(w);
        }
        out.item = function (idx) {
            return idx >= 0 && idx < this.length ? this[idx] : null;
        };
        return out;
    }

    function nodeListFromIds(ids) {
        return wrapNodeList(ids);
    }

    function scheduleMutationNotify() {
        if (mutationNotifyScheduled) return;
        mutationNotifyScheduled = true;
        queueMicrotaskFn(() => {
            mutationNotifyScheduled = false;
            deliverMutationRecords();
        });
    }

    function observerWants(observer, targetId, type, attrName) {
        for (let i = 0; i < observer._targets.length; i++) {
            const watch = observer._targets[i];
            const opts = watch.options;
            if (type === "childList" && !opts.childList) continue;
            if (type === "attributes" && !opts.attributes) continue;
            if (type === "characterData" && !opts.characterData) continue;
            if (type === "attributes" && opts.attributeFilter && attrName) {
                if (opts.attributeFilter.indexOf(String(attrName).toLowerCase()) < 0) continue;
            }
            if (watch.id === targetId) return opts;
            if (opts.subtree && host.contains(watch.id, targetId)) return opts;
        }
        return null;
    }

    function queueMutationRecord(record) {
        if (mutationObservers.length === 0) return;
        const targetId = record._targetId;
        for (let i = 0; i < mutationObservers.length; i++) {
            const observer = mutationObservers[i];
            const opts = observerWants(observer, targetId, record.type, record.attributeName);
            if (!opts) continue;
            const copy = {
                type: record.type,
                target: record.target,
                addedNodes: record.addedNodes,
                removedNodes: record.removedNodes,
                previousSibling: record.previousSibling,
                nextSibling: record.nextSibling,
                attributeName: record.attributeName,
                attributeNamespace: null,
                oldValue: null,
            };
            if (record.type === "attributes" && opts.attributeOldValue) copy.oldValue = record.oldValue;
            if (record.type === "characterData" && opts.characterDataOldValue) copy.oldValue = record.oldValue;
            observer._records.push(copy);
        }
        scheduleMutationNotify();
    }

    function deliverMutationRecords() {
        const snapshot = mutationObservers.slice();
        for (let i = 0; i < snapshot.length; i++) {
            const observer = snapshot[i];
            if (!observer._records.length) continue;
            const records = observer.takeRecords();
            try {
                observer._callback(records, observer);
            } catch (err) {
                recordDispatchError(err);
            }
        }
    }

    function notifyChildListMutation(parentId, addedIds, removedIds, prevId, nextId) {
        if (parentId < 0) return;
        queueMutationRecord({
            type: "childList",
            _targetId: parentId,
            target: wrapNode(parentId),
            addedNodes: nodeListFromIds(addedIds || []),
            removedNodes: nodeListFromIds(removedIds || []),
            previousSibling: prevId > 0 ? wrapNode(prevId) : null,
            nextSibling: nextId > 0 ? wrapNode(nextId) : null,
            attributeName: null,
            oldValue: null,
        });
    }

    function notifyAttributeMutation(targetId, name, oldValue) {
        if (targetId <= 0) return;
        queueMutationRecord({
            type: "attributes",
            _targetId: targetId,
            target: wrapNode(targetId),
            addedNodes: nodeListFromIds([]),
            removedNodes: nodeListFromIds([]),
            previousSibling: null,
            nextSibling: null,
            attributeName: String(name).toLowerCase(),
            oldValue: oldValue === undefined ? null : oldValue,
        });
    }

    function notifyCharacterDataMutation(targetId, oldValue) {
        if (targetId < 0) return;
        queueMutationRecord({
            type: "characterData",
            _targetId: targetId,
            target: wrapNode(targetId),
            addedNodes: nodeListFromIds([]),
            removedNodes: nodeListFromIds([]),
            previousSibling: null,
            nextSibling: null,
            attributeName: null,
            oldValue: oldValue === undefined ? null : oldValue,
        });
    }

    function makeDomRect(x, y, w, h) {
        const rect = {
            x: x, y: y, width: w, height: h,
            top: y, left: x, right: x + w, bottom: y + h,
        };
        rect.toJSON = function () { return rect; };
        return rect;
    }

    class NodeBase {
        constructor(id) {
            nodeIds.set(this, id);
        }
        get ownerDocument() { return documentObj; }
        get parentNode() {
            const pid = host.parentNode(getNodeId(this));
            return pid < 0 ? null : wrapNode(pid);
        }
        get parentElement() {
            const pid = host.parentNode(getNodeId(this));
            if (pid <= 0) return null;
            return host.nodeType(pid) === 1 ? wrapNode(pid) : null;
        }
        get nextSibling() {
            return wrapNode(host.nextSibling(getNodeId(this)));
        }
        get previousSibling() {
            return wrapNode(host.prevSibling(getNodeId(this)));
        }
        get childNodes() {
            return wrapNodeList(host.childNodes(getNodeId(this)));
        }
        get firstChild() {
            const kids = host.childNodes(getNodeId(this));
            return kids.length > 0 ? wrapNode(kids[0]) : null;
        }
        get lastChild() {
            const kids = host.childNodes(getNodeId(this));
            return kids.length > 0 ? wrapNode(kids[kids.length - 1]) : null;
        }
        remove() {
            const id = getNodeId(this);
            const parentId = host.parentNode(id);
            const prevId = host.prevSibling(id);
            const nextId = host.nextSibling(id);
            host.removeNode(id);
            if (parentId >= 0) notifyChildListMutation(parentId, [], [id], prevId, nextId);
        }
        cloneNode(deep) {
            const nid = host.cloneNode(getNodeId(this), !!deep);
            return wrapNode(nid);
        }
        isSameNode(other) {
            return getNodeId(this) >= 0 && getNodeId(this) === getNodeId(other);
        }
        isEqualNode(other) {
            if (!other || typeof other !== "object") return false;
            const a = getNodeId(this);
            const b = getNodeId(other);
            if (a < 0 || b < 0) return false;
            if (a === b) return true;
            if (this.nodeType !== other.nodeType) return false;
            if (this.nodeName !== other.nodeName) return false;
            if (this.nodeType === 3 || this.nodeType === 8) {
                return this.nodeValue === other.nodeValue;
            }
            if (this.nodeType === 1) {
                const an = host.getAttrNames(a);
                const bn = host.getAttrNames(b);
                if (an.length !== bn.length) return false;
                for (let i = 0; i < an.length; i++) {
                    const name = an[i];
                    if (host.getAttr(a, name) !== host.getAttr(b, name)) return false;
                }
            }
            const ac = host.childNodes(a);
            const bc = host.childNodes(b);
            if (ac.length !== bc.length) return false;
            for (let i = 0; i < ac.length; i++) {
                const ca = wrapNode(ac[i]);
                const cb = wrapNode(bc[i]);
                if (!ca || !cb || !ca.isEqualNode(cb)) return false;
            }
            return true;
        }
        contains(other) {
            const oid = getNodeId(other);
            if (oid < 0) return false;
            return host.contains(getNodeId(this), oid);
        }
        addEventListener(type, fn, options) {
            addListener(getNodeId(this), String(type), fn, options);
        }
        removeEventListener(type, fn) {
            removeListener(getNodeId(this), String(type), fn);
        }
        dispatchEvent(ev) {
            return dispatchOnKey(getNodeId(this), ev);
        }
    }

    class TextNode extends NodeBase {
        get nodeType() { return 3; }
        get nodeName() { return "#text"; }
        get data() { return host.getText(getNodeId(this)); }
        set data(v) {
            const id = getNodeId(this);
            const oldValue = host.getText(id);
            host.setText(id, String(v));
            notifyCharacterDataMutation(id, oldValue);
        }
        get nodeValue() { return host.getText(getNodeId(this)); }
        set nodeValue(v) { this.data = v; }
        get textContent() { return host.getText(getNodeId(this)); }
        set textContent(v) { this.data = v === null || v === undefined ? "" : String(v); }
    }

    class CommentNode extends NodeBase {
        get nodeType() { return 8; }
        get nodeName() { return "#comment"; }
        get data() { return host.getText(getNodeId(this)); }
        get nodeValue() { return host.getText(getNodeId(this)); }
        get textContent() { return host.getText(getNodeId(this)); }
    }

    class Element extends NodeBase {
        constructor(id) {
            super(id);
            this._classList = null;
            this._style = null;
            this._dataset = null;
        }
        get nodeType() { return 1; }
        get tagName() { return (host.tagName(getNodeId(this)) || "").toUpperCase(); }
        get nodeName() { return this.tagName; }
        get id() { return host.getAttr(getNodeId(this), "id") || ""; }
        set id(v) {
            const nid = getNodeId(this);
            const oldValue = host.getAttr(nid, "id");
            host.setAttr(nid, "id", String(v));
            notifyAttributeMutation(nid, "id", oldValue);
        }
        get className() { return host.getAttr(getNodeId(this), "class") || ""; }
        set className(v) {
            const nid = getNodeId(this);
            const oldValue = host.getAttr(nid, "class");
            host.setAttr(nid, "class", String(v));
            notifyAttributeMutation(nid, "class", oldValue);
        }
        get value() {
            const val = host.getAttr(getNodeId(this), "value");
            return val === null ? "" : val;
        }
        set value(v) {
            host.setAttr(getNodeId(this), "value", v === null || v === undefined ? "" : String(v));
        }
        get checked() { return host.hasAttr(getNodeId(this), "checked"); }
        set checked(v) {
            if (v) host.setAttr(getNodeId(this), "checked", "");
            else host.removeAttr(getNodeId(this), "checked");
        }
        get disabled() { return host.hasAttr(getNodeId(this), "disabled"); }
        set disabled(v) {
            if (v) host.setAttr(getNodeId(this), "disabled", "");
            else host.removeAttr(getNodeId(this), "disabled");
        }
        get href() { return host.getAttr(getNodeId(this), "href") || ""; }
        set href(v) { host.setAttr(getNodeId(this), "href", String(v)); }
        get src() { return host.getAttr(getNodeId(this), "src") || ""; }
        set src(v) { host.setAttr(getNodeId(this), "src", String(v)); }
        get type() { return host.getAttr(getNodeId(this), "type") || ""; }
        set type(v) { host.setAttr(getNodeId(this), "type", String(v)); }
        get name() { return host.getAttr(getNodeId(this), "name") || ""; }
        set name(v) { host.setAttr(getNodeId(this), "name", String(v)); }
        get placeholder() { return host.getAttr(getNodeId(this), "placeholder") || ""; }
        set placeholder(v) { host.setAttr(getNodeId(this), "placeholder", String(v)); }
        get alt() { return host.getAttr(getNodeId(this), "alt") || ""; }
        set alt(v) { host.setAttr(getNodeId(this), "alt", String(v)); }
        get title() { return host.getAttr(getNodeId(this), "title") || ""; }
        set title(v) { host.setAttr(getNodeId(this), "title", String(v)); }
        get textContent() { return host.getText(getNodeId(this)); }
        set textContent(v) {
            const nid = getNodeId(this);
            const removed = host.childNodes(nid);
            host.setText(nid, v === null || v === undefined ? "" : String(v));
            const added = host.childNodes(nid);
            notifyChildListMutation(nid, added, removed, -1, -1);
        }
        get text() { return this.textContent; }
        set text(v) { this.textContent = v; }
        getContext(kind) {
            if (String(this.tagName || "").toLowerCase() !== "canvas") return null;
            const canvas = this;
            const gradStub = { addColorStop() {} };
            const ctx2d = {
                canvas,
                fillStyle: "#000",
                strokeStyle: "#000",
                lineWidth: 1,
                lineCap: "butt",
                lineJoin: "miter",
                miterLimit: 10,
                globalAlpha: 1,
                globalCompositeOperation: "source-over",
                shadowBlur: 0,
                shadowColor: "rgba(0,0,0,0)",
                shadowOffsetX: 0,
                shadowOffsetY: 0,
                font: "10px sans-serif",
                textAlign: "start",
                textBaseline: "alphabetic",
                save() {},
                restore() {},
                translate() {},
                rotate() {},
                scale() {},
                transform() {},
                setTransform() {},
                resetTransform() {},
                beginPath() {},
                closePath() {},
                moveTo() {},
                lineTo() {},
                bezierCurveTo() {},
                quadraticCurveTo() {},
                arc() {},
                arcTo() {},
                ellipse() {},
                rect() {},
                roundRect() {},
                fill() {},
                stroke() {},
                clip() {},
                fillText() {},
                strokeText() {},
                clearRect() {},
                fillRect() {},
                strokeRect() {},
                drawImage() {},
                setLineDash() {},
                getLineDash() { return []; },
                createLinearGradient() { return gradStub; },
                createRadialGradient() { return gradStub; },
                createPattern() { return null; },
                measureText(text) {
                    const s = text === undefined || text === null ? "" : String(text);
                    const width = s.length * 6;
                    return {
                        width,
                        actualBoundingBoxAscent: 8,
                        actualBoundingBoxDescent: 2,
                        actualBoundingBoxLeft: 0,
                        actualBoundingBoxRight: width,
                        fontBoundingBoxAscent: 9,
                        fontBoundingBoxDescent: 2,
                    };
                },
                createImageData(w, h) {
                    const width = Math.max(0, w | 0);
                    const height = Math.max(0, h | 0);
                    return { data: new Uint8ClampedArray(width * height * 4), width, height };
                },
                putImageData() {},
                getImageData(x, y, w, h) {
                    const width = Math.max(0, w | 0);
                    const height = Math.max(0, h | 0);
                    return { data: new Uint8ClampedArray(width * height * 4), width, height };
                },
            };
            return String(kind || "").toLowerCase() === "2d" ? ctx2d : null;
        }
        toDataURL() {
            if (String(this.tagName || "").toLowerCase() !== "canvas") return "";
            // 1x1 transparent PNG
            return "data:image/png;base64,iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAQAAAC1HAwCAAAAC0lEQVR42mNkYAAAAAYAAjCB0C8AAAAASUVORK5CYII=";
        }
        get contentWindow() {
            if (String(this.tagName || "").toLowerCase() !== "iframe") return undefined;
            return null;
        }
        get contentDocument() {
            if (String(this.tagName || "").toLowerCase() !== "iframe") return undefined;
            return null;
        }
        get innerText() { return host.getText(getNodeId(this)); }
        set innerText(v) { this.textContent = v; }
        get innerHTML() { return host.getInnerHtml(getNodeId(this)); }
        set innerHTML(v) {
            const nid = getNodeId(this);
            const removed = host.childNodes(nid);
            host.setInnerHtml(nid, v === null || v === undefined ? "" : String(v));
            const added = host.childNodes(nid);
            notifyChildListMutation(nid, added, removed, -1, -1);
        }
        getAttribute(name) { return host.getAttr(getNodeId(this), String(name)); }
        getAttributeNS(_ns, name) { return this.getAttribute(name); }
        setAttribute(name, val) {
            const nid = getNodeId(this);
            const attr = String(name);
            const oldValue = host.getAttr(nid, attr);
            host.setAttr(nid, attr, String(val));
            notifyAttributeMutation(nid, attr, oldValue);
        }
        setAttributeNS(_ns, name, val) { this.setAttribute(name, val); }
        removeAttribute(name) {
            const nid = getNodeId(this);
            const attr = String(name);
            const oldValue = host.getAttr(nid, attr);
            host.removeAttr(nid, attr);
            notifyAttributeMutation(nid, attr, oldValue);
        }
        removeAttributeNS(_ns, name) { this.removeAttribute(name); }
        hasAttribute(name) { return host.hasAttr(getNodeId(this), String(name)); }
        hasAttributeNS(_ns, name) { return this.hasAttribute(name); }
        get namespaceURI() { return this._namespaceURI || "http://www.w3.org/1999/xhtml"; }
        toggleAttribute(name, force) {
            const n = String(name);
            const has = host.hasAttr(getNodeId(this), n);
            const want = force === undefined ? !has : !!force;
            if (want) host.setAttr(getNodeId(this), n, "");
            else host.removeAttr(getNodeId(this), n);
            return want;
        }
        get classList() {
            if (!this._classList) this._classList = createClassList(getNodeId(this));
            return this._classList;
        }
        get style() {
            if (!this._style) this._style = createStyleProxy(getNodeId(this));
            return this._style;
        }
        set style(val) {
            if (val === null || val === undefined || String(val).trim() === "") {
                host.removeAttr(getNodeId(this), "style");
            } else {
                host.setAttr(getNodeId(this), "style", String(val));
            }
        }
        get dataset() {
            if (!this._dataset) this._dataset = createDatasetProxy(getNodeId(this));
            return this._dataset;
        }
        get children() {
            return wrapNodeList(host.elementChildren(getNodeId(this)));
        }
        get firstElementChild() {
            const els = host.elementChildren(getNodeId(this));
            return els.length > 0 ? wrapNode(els[0]) : null;
        }
        get lastElementChild() {
            const els = host.elementChildren(getNodeId(this));
            return els.length > 0 ? wrapNode(els[els.length - 1]) : null;
        }
        get nextElementSibling() {
            let cur = host.nextSibling(getNodeId(this));
            while (cur > 0) {
                if (host.nodeType(cur) === 1) return wrapNode(cur);
                cur = host.nextSibling(cur);
            }
            return null;
        }
        get previousElementSibling() {
            let cur = host.prevSibling(getNodeId(this));
            while (cur > 0) {
                if (host.nodeType(cur) === 1) return wrapNode(cur);
                cur = host.prevSibling(cur);
            }
            return null;
        }
        appendChild(child) {
            const cid = getNodeId(child);
            if (cid < 0) return child;
            const pid = getNodeId(this);
            const prevId = host.childNodes(pid);
            const prev = prevId.length > 0 ? prevId[prevId.length - 1] : -1;
            host.appendChild(pid, cid);
            notifyChildListMutation(pid, [cid], [], prev, -1);
            return child;
        }
        removeChild(child) {
            const cid = getNodeId(child);
            if (cid < 0) return child;
            const pid = getNodeId(this);
            const prevId = host.prevSibling(cid);
            const nextId = host.nextSibling(cid);
            host.removeChild(pid, cid);
            notifyChildListMutation(pid, [], [cid], prevId, nextId);
            return child;
        }
        insertBefore(newChild, refChild) {
            const nid = getNodeId(newChild);
            const rid = refChild ? getNodeId(refChild) : -1;
            const pid = getNodeId(this);
            if (nid >= 0) {
                const prevId = rid >= 0 ? host.prevSibling(rid) : (host.childNodes(pid).slice(-1)[0] || -1);
                host.insertBefore(pid, nid, rid);
                notifyChildListMutation(pid, [nid], [], prevId, rid);
            }
            return newChild;
        }
        replaceChild(newChild, oldChild) {
            const nid = getNodeId(newChild);
            const oid = getNodeId(oldChild);
            const pid = getNodeId(this);
            if (nid >= 0 && oid >= 0) {
                const prevId = host.prevSibling(oid);
                const nextId = host.nextSibling(oid);
                host.replaceChild(pid, nid, oid);
                notifyChildListMutation(pid, [nid], [oid], prevId, nextId);
            }
            return oldChild;
        }
        append(...nodes) {
            for (let i = 0; i < nodes.length; i++) {
                const n = nodes[i];
                if (typeof n === "string") {
                    host.appendChild(getNodeId(this), host.createText(n));
                } else {
                    this.appendChild(n);
                }
            }
        }
        prepend(...nodes) {
            const first = host.childNodes(getNodeId(this));
            const refId = first.length > 0 ? first[0] : -1;
            for (let i = 0; i < nodes.length; i++) {
                const n = nodes[i];
                const nid = typeof n === "string" ? host.createText(n) : getNodeId(n);
                if (nid >= 0) host.insertBefore(getNodeId(this), nid, refId);
            }
        }
        matches(selector) {
            return host.matches(getNodeId(this), String(selector));
        }
        closest(selector) {
            return wrapNode(host.closest(getNodeId(this), String(selector)));
        }
        querySelector(selector) {
            return wrapNode(host.querySelector(getNodeId(this), String(selector)));
        }
        querySelectorAll(selector) {
            return wrapNodeList(host.querySelectorAll(getNodeId(this), String(selector)));
        }
        getElementsByTagName(tag) {
            return wrapNodeList(host.querySelectorAll(getNodeId(this), String(tag)));
        }
        getElementsByClassName(cls) {
            const sel = String(cls).trim().split(/\s+/).filter(Boolean).map((c) => "." + c).join("");
            if (!sel) return wrapNodeList([]);
            return wrapNodeList(host.querySelectorAll(getNodeId(this), sel));
        }
        get onclick() { return getPropHandler(getNodeId(this), "onclick"); }
        set onclick(fn) { setPropHandler(getNodeId(this), "onclick", fn); }
        get onchange() { return getPropHandler(getNodeId(this), "onchange"); }
        set onchange(fn) { setPropHandler(getNodeId(this), "onchange", fn); }
        get oninput() { return getPropHandler(getNodeId(this), "oninput"); }
        set oninput(fn) { setPropHandler(getNodeId(this), "oninput", fn); }
        get onsubmit() { return getPropHandler(getNodeId(this), "onsubmit"); }
        set onsubmit(fn) { setPropHandler(getNodeId(this), "onsubmit", fn); }
        click() {
            const ev = new Event("click", { bubbles: true, cancelable: true });
            dispatchOnKey(getNodeId(this), ev);
        }
        focus() {
            activeElementId = getNodeId(this);
        }
        blur() {
            if (activeElementId === getNodeId(this)) activeElementId = -1;
        }
        submit() {
            const ev = new Event("submit", { bubbles: true, cancelable: true });
            dispatchOnKey(getNodeId(this), ev);
        }
        attachShadow(init) {
            const mode = init && typeof init === "object" ? String(init.mode || "") : "";
            if (mode !== "open" && mode !== "closed") {
                throw new TypeError("attachShadow requires mode 'open' or 'closed'");
            }
            const sr = host.attachShadow(getNodeId(this), mode);
            if (sr === -2) {
                throw new TypeError("attachShadow requires mode 'open' or 'closed'");
            }
            if (sr < 0) {
                throw new Error("Failed to execute 'attachShadow': Shadow root cannot be created on a host which already hosts a shadow tree.");
            }
            return wrapNode(sr);
        }
        get shadowRoot() {
            return wrapNode(host.shadowRoot(getNodeId(this)));
        }
        getBoundingClientRect() {
            return makeDomRect(0, 0, 0, 0);
        }
        getClientRects() {
            return [this.getBoundingClientRect()];
        }
    }

    class ShadowRoot extends NodeBase {
        get nodeType() { return 11; }
        get nodeName() { return "#document-fragment"; }
        get mode() { return host.shadowMode(getNodeId(this)) || "closed"; }
        get host() {
            const pid = host.parentNode(getNodeId(this));
            return pid > 0 ? wrapNode(pid) : null;
        }
        get innerHTML() { return host.getInnerHtml(getNodeId(this)); }
        set innerHTML(v) {
            const nid = getNodeId(this);
            const removed = host.childNodes(nid);
            host.setInnerHtml(nid, v === null || v === undefined ? "" : String(v));
            notifyChildListMutation(nid, host.childNodes(nid), removed, -1, -1);
        }
        get textContent() { return host.getText(getNodeId(this)); }
        set textContent(v) {
            const nid = getNodeId(this);
            const removed = host.childNodes(nid);
            host.setText(nid, v === null || v === undefined ? "" : String(v));
            notifyChildListMutation(nid, host.childNodes(nid), removed, -1, -1);
        }
        get children() {
            return wrapNodeList(host.elementChildren(getNodeId(this)));
        }
        get firstElementChild() {
            const els = host.elementChildren(getNodeId(this));
            return els.length > 0 ? wrapNode(els[0]) : null;
        }
        get lastElementChild() {
            const els = host.elementChildren(getNodeId(this));
            return els.length > 0 ? wrapNode(els[els.length - 1]) : null;
        }
        appendChild(child) {
            const cid = getNodeId(child);
            if (cid < 0) return child;
            const pid = getNodeId(this);
            host.appendChild(pid, cid);
            notifyChildListMutation(pid, [cid], [], -1, -1);
            return child;
        }
        removeChild(child) {
            const cid = getNodeId(child);
            if (cid < 0) return child;
            const pid = getNodeId(this);
            host.removeChild(pid, cid);
            notifyChildListMutation(pid, [], [cid], -1, -1);
            return child;
        }
        append(...nodes) {
            for (let i = 0; i < nodes.length; i++) {
                const n = nodes[i];
                if (typeof n === "string") {
                    const tid = host.createText(n);
                    host.appendChild(getNodeId(this), tid);
                    notifyChildListMutation(getNodeId(this), [tid], [], -1, -1);
                } else {
                    this.appendChild(n);
                }
            }
        }
        querySelector(selector) {
            return wrapNode(host.querySelector(getNodeId(this), String(selector)));
        }
        querySelectorAll(selector) {
            return wrapNodeList(host.querySelectorAll(getNodeId(this), String(selector)));
        }
        getElementById(id) {
            const target = String(id);
            if (!target) return null;
            return wrapNode(host.getElementByIdIn(getNodeId(this), target));
        }
        getElementsByTagName(tag) {
            return wrapNodeList(host.querySelectorAll(getNodeId(this), String(tag)));
        }
    }

    // --- Location ---
    function getLocParts() {
        if (locationOverride) return locationOverride;
        try {
            return JSON.parse(host.getLocationJson());
        } catch (_) {
            return { href: "", protocol: "", host: "", hostname: "", port: "", pathname: "/", search: "", hash: "", origin: "" };
        }
    }

    function applyLocationHref(href) {
        try {
            const raw = host.parseUrlJson(String(href), getLocParts().href || "");
            const p = JSON.parse(raw);
            if (p.error) {
                locationOverride = {
                    href: String(href),
                    protocol: "",
                    host: "",
                    hostname: "",
                    port: "",
                    pathname: "/",
                    search: "",
                    hash: "",
                    origin: "null",
                };
                return;
            }
            locationOverride = p;
        } catch (_) {
            locationOverride = getLocParts();
            locationOverride.href = String(href);
        }
    }

    const locationObj = {
        get href() { return getLocParts().href; },
        set href(v) { applyLocationHref(v); },
        get protocol() { return getLocParts().protocol; },
        get host() { return getLocParts().host; },
        get hostname() { return getLocParts().hostname; },
        get port() { return getLocParts().port; },
        get pathname() { return getLocParts().pathname; },
        set pathname(v) {
            const cur = getLocParts();
            const path = String(v || "/");
            applyLocationHref((cur.origin && cur.origin !== "null" ? cur.origin : "") + (path.startsWith("/") ? path : "/" + path) + (cur.search || "") + (cur.hash || ""));
        },
        get search() { return getLocParts().search; },
        set search(v) {
            const cur = getLocParts();
            let s = String(v || "");
            if (s && s[0] !== "?") s = "?" + s;
            applyLocationHref((cur.href || "").split("#")[0].split("?")[0] + s + (cur.hash || ""));
        },
        get hash() { return getLocParts().hash; },
        set hash(v) {
            const cur = getLocParts();
            let h = String(v || "");
            if (h && h[0] !== "#") h = "#" + h;
            applyLocationHref((cur.href || "").split("#")[0] + h);
        },
        get origin() { return getLocParts().origin; },
        toString() { return getLocParts().href; },
        assign(url) { applyLocationHref(url); },
        replace(url) { applyLocationHref(url); },
        reload() {},
    };

    function makeHTMLDocument(ids) {
        const html = wrapNode(ids.html);
        const head = wrapNode(ids.head);
        const body = wrapNode(ids.body);
        const doc = {
            nodeType: 9,
            nodeName: "#document",
            documentElement: html,
            head,
            body,
            defaultView: globalThis,
            implementation: documentObj.implementation,
            createElement(tag) { return documentObj.createElement(tag); },
            createElementNS(ns, tag) { return documentObj.createElementNS(ns, tag); },
            createTextNode(text) { return documentObj.createTextNode(text); },
            createComment(text) { return documentObj.createComment(text); },
            createDocumentFragment() { return documentObj.createDocumentFragment(); },
            getElementById(id) { return html ? html.querySelector("#" + String(id)) : null; },
            querySelector(sel) { return html ? html.querySelector(sel) : null; },
            querySelectorAll(sel) { return html ? html.querySelectorAll(sel) : []; },
            getElementsByTagName(tag) { return html ? html.getElementsByTagName(tag) : []; },
        };
        return doc;
    }

    // --- Document ---
    const documentObj = {
        nodeType: 9,
        nodeName: "#document",
        get documentElement() { return wrapNode(host.documentElement()); },
        get head() { return wrapNode(host.head()); },
        get body() { return wrapNode(host.body()); },
        get title() { return host.getTitle(); },
        set title(v) { host.setTitle(String(v)); },
        get URL() { return locationObj.href; },
        get documentURI() { return locationObj.href; },
        get location() { return locationObj; },
        get readyState() { return host.getReadyState(); },
        get activeElement() { return activeElementId >= 0 ? wrapNode(activeElementId) : this.body; },
        getElementById(id) {
            const target = String(id);
            if (!target) return null;
            return wrapNode(host.getElementById(target));
        },
        querySelector(selector) {
            return wrapNode(host.querySelector(0, String(selector)));
        },
        querySelectorAll(selector) {
            return wrapNodeList(host.querySelectorAll(0, String(selector)));
        },
        getElementsByTagName(tag) {
            return wrapNodeList(host.querySelectorAll(0, String(tag)));
        },
        getElementsByClassName(cls) {
            const sel = String(cls).trim().split(/\s+/).filter(Boolean).map((c) => "." + c).join("");
            if (!sel) return wrapNodeList([]);
            return wrapNodeList(host.querySelectorAll(0, sel));
        },
        implementation: {
            createHTMLDocument(title) {
                const ids = JSON.parse(host.createHtmlDocument(title === undefined ? "" : String(title)));
                return makeHTMLDocument(ids);
            },
        },
        createElement(tag) {
            return wrapNode(host.createElement(String(tag)));
        },
        createElementNS(ns, tag) {
            const el = wrapNode(host.createElement(String(tag)));
            if (el) el._namespaceURI = ns === null || ns === undefined ? null : String(ns);
            return el;
        },
        createTextNode(text) {
            return wrapNode(host.createText(String(text)));
        },
        createComment(text) {
            return wrapNode(host.createComment(String(text)));
        },
        createDocumentFragment() {
            return wrapNode(host.createDocumentFragment());
        },
        write(...parts) {
            const html = parts.map((p) => String(p)).join("");
            const body = documentObj.body;
            if (!body || !html) return;
            const tmp = documentObj.createElement("div");
            tmp.innerHTML = html;
            while (tmp.firstChild) body.appendChild(tmp.firstChild);
        },
        writeln(...parts) {
            documentObj.write(parts.map((p) => String(p)).join("") + "\n");
        },
        createEvent(name) {
            return new Event(name || "");
        },
        contains(other) {
            const oid = getNodeId(other);
            if (oid < 0) return false;
            return oid === 0 || host.contains(0, oid);
        },
        addEventListener(type, fn, options) {
            addListener(0, String(type), fn, options);
        },
        removeEventListener(type, fn) {
            removeListener(0, String(type), fn);
        },
        dispatchEvent(ev) {
            return dispatchOnKey(0, ev);
        },
    };
    nodeIds.set(documentObj, 0);

    // --- Minimal privacy-respecting Navigator ---
    const navigatorObj = {
        userAgent: "Orvix/0.1",
        appName: "Orvix",
        platform: "",
        doNotTrack: "1",
        language: "en",
        languages: Object.freeze(["en"]),
        webdriver: false,
        cookieEnabled: true,
        onLine: true,
        plugins: Object.freeze([]),
        mimeTypes: Object.freeze([]),
    };

    // --- History ---
    function currentHistoryUrl() {
        return getLocParts().href || "";
    }

    function resolveHistoryUrl(url) {
        if (url === undefined || url === null || url === "") return currentHistoryUrl();
        try {
            const raw = host.parseUrlJson(String(url), currentHistoryUrl());
            const p = JSON.parse(raw);
            if (p.error) {
                const err = new Error("Failed to construct URL for history: " + p.error);
                err.name = "SecurityError";
                throw err;
            }
            const current = getLocParts();
            if (current.origin && current.origin !== "null" && p.origin && p.origin !== current.origin) {
                const err = new Error("history URL must be same-origin");
                err.name = "SecurityError";
                throw err;
            }
            return p.href;
        } catch (err) {
            if (err && err.name === "SecurityError") throw err;
            return String(url);
        }
    }

    function firePopState() {
        const ev = new PopStateEvent("popstate", { state: historyObj.state, bubbles: false, cancelable: false });
        dispatchOnKey(-1, ev);
    }

    const historyEntries = [{ state: null, url: "" }];
    let historyIdx = 0;
    let historySeeded = false;

    function seedHistory() {
        if (historySeeded) return;
        historySeeded = true;
        historyEntries[0] = { state: null, url: currentHistoryUrl() };
    }

    const historyObj = {
        get length() { seedHistory(); return historyEntries.length; },
        get state() { seedHistory(); return historyEntries[historyIdx] ? historyEntries[historyIdx].state : null; },
        get scrollRestoration() { return "auto"; },
        set scrollRestoration(_) {},
        pushState(state, _title, url) {
            seedHistory();
            const href = resolveHistoryUrl(url);
            historyEntries.splice(historyIdx + 1);
            historyEntries.push({ state: state === undefined ? null : state, url: href });
            historyIdx = historyEntries.length - 1;
            applyLocationHref(href);
        },
        replaceState(state, _title, url) {
            seedHistory();
            const href = url === undefined || url === null || url === "" ? currentHistoryUrl() : resolveHistoryUrl(url);
            historyEntries[historyIdx] = { state: state === undefined ? null : state, url: href };
            applyLocationHref(href);
        },
        back() {
            this.go(-1);
        },
        forward() {
            this.go(1);
        },
        go(delta) {
            seedHistory();
            const d = Number(delta) || 0;
            if (d === 0) return;
            const next = Math.max(0, Math.min(historyEntries.length - 1, historyIdx + d));
            if (next === historyIdx) return;
            historyIdx = next;
            const entry = historyEntries[historyIdx];
            if (entry && entry.url) applyLocationHref(entry.url);
            firePopState();
        },
    };

    // --- In-memory per-origin Storage ---
    function createStorage(isLocal) {
        const target = {
            get length() { return host.storageLen(isLocal); },
            getItem(key) {
                const v = host.storageGet(isLocal, String(key));
                return v === undefined ? null : v;
            },
            setItem(key, value) {
                host.storageSet(isLocal, String(key), String(value));
            },
            removeItem(key) {
                host.storageRemove(isLocal, String(key));
            },
            clear() {
                host.storageClear(isLocal);
            },
            key(index) {
                const k = host.storageKey(isLocal, Number(index) | 0);
                return k === undefined ? null : k;
            },
        };
        return new Proxy(target, {
            get(t, prop) {
                if (typeof prop !== "string" || prop in t) return t[prop];
                const v = host.storageGet(isLocal, prop);
                return v === undefined ? undefined : v;
            },
            set(t, prop, value) {
                if (typeof prop !== "string") return false;
                if (prop in t) {
                    t[prop] = value;
                    return true;
                }
                host.storageSet(isLocal, prop, String(value));
                return true;
            },
            deleteProperty(t, prop) {
                if (typeof prop === "string" && !(prop in t)) {
                    host.storageRemove(isLocal, prop);
                    return true;
                }
                return false;
            },
        });
    }

    const localStorageObj = createStorage(true);
    const sessionStorageObj = createStorage(false);

    // --- Console (captured in Rust ring buffer, never stdout) ---
    function formatArg(a) {
        if (typeof a === "string") return a;
        if (a === null) return "null";
        if (a === undefined) return "undefined";
        if (typeof a === "object") {
            if (a instanceof Error || (typeof a.message === "string" && typeof a.stack === "string")) {
                const msg = a.name ? a.name + ": " + a.message : a.message;
                return a.stack ? msg + "\n" + String(a.stack) : msg;
            }
            try { return JSON.stringify(a); } catch (_) { return String(a); }
        }
        return String(a);
    }
    const consoleObj = {
        log(...args) { host.consolePush("log", args.map(formatArg).join(" ")); },
        info(...args) { host.consolePush("info", args.map(formatArg).join(" ")); },
        warn(...args) { host.consolePush("warn", args.map(formatArg).join(" ")); },
        error(...args) { host.consolePush("error", args.map(formatArg).join(" ")); },
        debug(...args) { host.consolePush("debug", args.map(formatArg).join(" ")); },
    };

    // --- Timers ---
    function setTimeoutFn(fn, delay, ...args) {
        if (typeof fn !== "function") {
            const code = String(fn);
            fn = () => (0, eval)(code);
        }
        const ms = Math.max(0, Number(delay) || 0);
        const id = host.setTimer(ms, false);
        if (id > 0) {
            timers.set(id, { fn, args, interval: false });
        }
        return id;
    }

    function setIntervalFn(fn, delay, ...args) {
        if (typeof fn !== "function") {
            const code = String(fn);
            fn = () => (0, eval)(code);
        }
        const ms = Math.max(1, Number(delay) || 1);
        const id = host.setTimer(ms, true);
        if (id > 0) {
            timers.set(id, { fn, args, interval: true });
        }
        return id;
    }

    function clearTimerFn(id) {
        const nid = Number(id) | 0;
        timers.delete(nid);
        host.clearTimer(nid);
    }

    function queueMicrotaskFn(fn) {
        if (typeof fn !== "function") throw new TypeError("queueMicrotask expects a function");
        Promise.resolve().then(fn);
    }

    function requestAnimationFrameFn(cb) {
        if (typeof cb !== "function") throw new TypeError("requestAnimationFrame expects a function");
        const id = host.setTimer(0, false);
        if (id > 0) {
            timers.set(id, {
                fn: function () { cb(performanceNow()); },
                args: [],
                interval: false,
            });
        }
        return id;
    }

    function cancelAnimationFrameFn(id) {
        clearTimerFn(id);
    }

    function performanceNow() {
        try {
            return Number(host.performanceNow()) || 0;
        } catch (_) {
            return 0;
        }
    }

    const performanceObj = {
        now: performanceNow,
        timeOrigin: Date.now(),
        timing: {},
        getEntries() { return []; },
        getEntriesByType() { return []; },
        getEntriesByName() { return []; },
        mark() {},
        measure() {},
        clearMarks() {},
        clearMeasures() {},
    };

    // --- XMLHttpRequest routed through the same host fetch path as fetch() ---
    function XMLHttpRequest() {
        this.readyState = 0;
        this.status = 0;
        this.statusText = "";
        this.responseText = "";
        this.response = "";
        this.responseURL = "";
        this.timeout = 0;
        this.withCredentials = false;
        this.onreadystatechange = null;
        this.onload = null;
        this.onerror = null;
        this.onloadend = null;
        this._method = "GET";
        this._url = "";
        this._headers = [];
        this._listeners = { readystatechange: [], load: [], error: [], loadend: [] };
        this._aborted = false;
        this._responseHeaders = [];
    }
    XMLHttpRequest.UNSENT = 0;
    XMLHttpRequest.OPENED = 1;
    XMLHttpRequest.HEADERS_RECEIVED = 2;
    XMLHttpRequest.LOADING = 3;
    XMLHttpRequest.DONE = 4;
    XMLHttpRequest.prototype.UNSENT = 0;
    XMLHttpRequest.prototype.OPENED = 1;
    XMLHttpRequest.prototype.HEADERS_RECEIVED = 2;
    XMLHttpRequest.prototype.LOADING = 3;
    XMLHttpRequest.prototype.DONE = 4;
    XMLHttpRequest.prototype.open = function (method, url) {
        this._method = String(method || "GET").toUpperCase();
        this._url = String(url || "");
        this.readyState = 1;
        this._notify("readystatechange");
    };
    XMLHttpRequest.prototype.setRequestHeader = function (name, value) {
        this._headers.push([String(name), String(value)]);
    };
    XMLHttpRequest.prototype.getResponseHeader = function (name) {
        const key = String(name).toLowerCase();
        for (let i = 0; i < this._responseHeaders.length; i++) {
            if (String(this._responseHeaders[i][0]).toLowerCase() === key) {
                return this._responseHeaders[i][1];
            }
        }
        return null;
    };
    XMLHttpRequest.prototype.getAllResponseHeaders = function () {
        return this._responseHeaders.map((p) => p[0] + ": " + p[1]).join("\r\n");
    };
    XMLHttpRequest.prototype.addEventListener = function (type, fn) {
        const t = String(type);
        if (!this._listeners[t]) this._listeners[t] = [];
        if (typeof fn === "function") this._listeners[t].push(fn);
    };
    XMLHttpRequest.prototype.removeEventListener = function (type, fn) {
        const list = this._listeners[String(type)];
        if (!list) return;
        const idx = list.indexOf(fn);
        if (idx >= 0) list.splice(idx, 1);
    };
    XMLHttpRequest.prototype.abort = function () {
        this._aborted = true;
        this.readyState = 0;
    };
    XMLHttpRequest.prototype._notify = function (type) {
        const ev = { type: type, target: this, currentTarget: this };
        const prop = this["on" + type];
        if (typeof prop === "function") {
            try { prop.call(this, ev); } catch (err) { recordDispatchError(err); }
        }
        const list = this._listeners[type] || [];
        for (let i = 0; i < list.length; i++) {
            try { list[i].call(this, ev); } catch (err) { recordDispatchError(err); }
        }
    };
    XMLHttpRequest.prototype.send = function (body) {
        if (this._aborted) return;
        try {
            const raw = host.fetch(
                this._url,
                this._method,
                JSON.stringify(this._headers),
                body === undefined || body === null ? null : String(body)
            );
            const data = JSON.parse(raw);
            if (data.error) {
                this.status = 0;
                this.statusText = String(data.error);
                this.readyState = 4;
                this._notify("readystatechange");
                this._notify("error");
                this._notify("loadend");
                return;
            }
            this.status = data.status | 0;
            this.statusText = data.statusText || "";
            this.responseText = data.body || "";
            this.response = this.responseText;
            this.responseURL = data.url || this._url;
            this._responseHeaders = Array.isArray(data.headers) ? data.headers : [];
            this.readyState = 4;
            this._notify("readystatechange");
            this._notify("load");
            this._notify("loadend");
        } catch (err) {
            this.status = 0;
            this.readyState = 4;
            this._notify("readystatechange");
            this._notify("error");
            this._notify("loadend");
        }
    };

    function DateTimeFormat(locales, options) {
        if (!(this instanceof DateTimeFormat)) {
            return new DateTimeFormat(locales, options);
        }
        this._locales = locales;
        this._options = options && typeof options === "object" ? options : {};
    }
    DateTimeFormat.prototype.resolvedOptions = function () {
        return {
            locale: "en",
            calendar: "gregory",
            numberingSystem: "latn",
            timeZone: "UTC",
            hour12: false,
        };
    };
    DateTimeFormat.prototype.format = function (date) {
        const d = date instanceof Date ? date : new Date(date === undefined ? Date.now() : date);
        return isNaN(d.getTime()) ? "Invalid Date" : d.toISOString();
    };
    const IntlObj = {
        DateTimeFormat: DateTimeFormat,
    };

    function getComputedStyleFn(el) {
        const id = getNodeId(el);
        const decl = {
            getPropertyValue(prop) {
                if (id < 0) return "";
                return host.getComputedStyle(id, String(prop || "").toLowerCase()) || "";
            },
        };
        return new Proxy(decl, {
            get(target, prop) {
                if (typeof prop !== "string" || prop in target) return target[prop];
                return target.getPropertyValue(camelToKebab(prop));
            },
        });
    }

    function matchMediaFn(query) {
        const q = String(query || "");
        return {
            media: q,
            matches: false,
            onchange: null,
            addListener() {},
            removeListener() {},
            addEventListener() {},
            removeEventListener() {},
            dispatchEvent() { return true; },
        };
    }

    const cryptoObj = {
        getRandomValues(arr) {
            if (!arr || typeof arr.length !== "number") {
                throw new TypeError("Expected an array-like object");
            }
            for (let i = 0; i < arr.length; i++) {
                arr[i] = (Math.random() * 256) & 255;
            }
            return arr;
        },
        randomUUID() {
            const hex = [];
            for (let i = 0; i < 16; i++) hex.push(((Math.random() * 256) & 255).toString(16).padStart(2, "0"));
            hex[6] = ((parseInt(hex[6], 16) & 0x0f) | 0x40).toString(16).padStart(2, "0");
            hex[8] = ((parseInt(hex[8], 16) & 0x3f) | 0x80).toString(16).padStart(2, "0");
            return hex.slice(0, 4).join("") + "-" + hex.slice(4, 6).join("") + "-" + hex.slice(6, 8).join("") + "-" + hex.slice(8, 10).join("") + "-" + hex.slice(10, 16).join("");
        },
    };

    // --- fetch() strictly routed through orvix-net::HttpClient ---
    function makeHeaders(pairs) {
        const map = new Map();
        if (Array.isArray(pairs)) {
            for (let i = 0; i < pairs.length; i++) {
                const pair = pairs[i];
                if (Array.isArray(pair) && pair.length >= 2) {
                    map.set(String(pair[0]).toLowerCase(), String(pair[1]));
                }
            }
        }
        return {
            get(name) {
                const v = map.get(String(name).toLowerCase());
                return v === undefined ? null : v;
            },
            has(name) {
                return map.has(String(name).toLowerCase());
            },
            entries() {
                return map.entries();
            },
        };
    }

    function fetchFn(input, options) {
        const url = typeof input === "string" ? input : (input && input.url ? String(input.url) : String(input));
        const opts = options && typeof options === "object" ? options : {};
        const method = opts.method ? String(opts.method).toUpperCase() : "GET";
        const headersList = [];
        if (opts.headers && typeof opts.headers === "object") {
            if (typeof opts.headers.entries === "function") {
                for (const [k, v] of opts.headers.entries()) {
                    headersList.push([String(k), String(v)]);
                }
            } else {
                const keys = Object.keys(opts.headers);
                for (let i = 0; i < keys.length; i++) {
                    headersList.push([keys[i], String(opts.headers[keys[i]])]);
                }
            }
        }
        const body = opts.body === undefined || opts.body === null ? null : String(opts.body);
        if (opts.signal && opts.signal.aborted) {
            const reason = opts.signal.reason !== undefined
                ? opts.signal.reason
                : new DOMException("The operation was aborted.", "AbortError");
            return Promise.reject(reason);
        }
        try {
            const raw = host.fetch(url, method, JSON.stringify(headersList), body);
            const data = JSON.parse(raw);
            if (data.error) {
                return Promise.reject(new TypeError(data.error));
            }
            const bodyText = data.body || "";
            const status = data.status | 0;
            const resp = {
                ok: status >= 200 && status < 300,
                status,
                statusText: data.statusText || "",
                url: data.url || url,
                headers: makeHeaders(data.headers),
                text() { return Promise.resolve(bodyText); },
                arrayBuffer() {
                    const bytes = new TextEncoder().encode(bodyText);
                    return Promise.resolve(bytes.buffer);
                },
                json() {
                    try {
                        return Promise.resolve(JSON.parse(bodyText));
                    } catch (e) {
                        return Promise.reject(e);
                    }
                },
                clone() {
                    return Object.assign({}, resp);
                },
            };
            return Promise.resolve(resp);
        } catch (err) {
            return Promise.reject(new TypeError(String(err && err.message ? err.message : err)));
        }
    }

    // --- btoa / atob ---
    const B64 = "ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    function btoaFn(input) {
        const str = String(input);
        let out = "";
        for (let i = 0; i < str.length; i += 3) {
            const a = str.charCodeAt(i);
            const b = i + 1 < str.length ? str.charCodeAt(i + 1) : NaN;
            const c = i + 2 < str.length ? str.charCodeAt(i + 2) : NaN;
            if (a > 255 || (!isNaN(b) && b > 255) || (!isNaN(c) && c > 255)) {
                throw new Error("InvalidCharacterError");
            }
            const triple = (a << 16) | ((isNaN(b) ? 0 : b) << 8) | (isNaN(c) ? 0 : c);
            out += B64[(triple >> 18) & 63];
            out += B64[(triple >> 12) & 63];
            out += isNaN(b) ? "=" : B64[(triple >> 6) & 63];
            out += isNaN(c) ? "=" : B64[triple & 63];
        }
        return out;
    }

    function atobFn(input) {
        const str = String(input).replace(/[\t\n\f\r ]+/g, "").replace(/=+$/, "");
        if (str.length % 4 === 1) throw new Error("InvalidCharacterError");
        let out = "";
        let bc = 0;
        let bs = 0;
        for (let i = 0; i < str.length; i++) {
            const idx = B64.indexOf(str[i]);
            if (idx === -1) throw new Error("InvalidCharacterError");
            bs = bc % 4 ? bs * 64 + idx : idx;
            if (bc++ % 4) {
                out += String.fromCharCode(255 & (bs >> ((-2 * bc) & 6)));
            }
        }
        return out;
    }

    // --- URLSearchParams / URL ---
    function formEncode(value) {
        return encodeURIComponent(String(value)).replace(/%20/g, "+").replace(/[!'()~]/g, (ch) => "%" + ch.charCodeAt(0).toString(16).toUpperCase());
    }

    function formDecode(value) {
        try {
            return decodeURIComponent(String(value).replace(/\+/g, " "));
        } catch (_) {
            return String(value).replace(/\+/g, " ");
        }
    }

    class URLSearchParams {
        constructor(init) {
            this._pairs = [];
            this._url = null;
            this._updatingUrl = false;
            if (init === undefined || init === null) {
                return;
            }
            if (typeof init === "string") {
                const s = init.startsWith("?") ? init.slice(1) : init;
                if (s) {
                    const parts = s.split("&");
                    for (let i = 0; i < parts.length; i++) {
                        if (!parts[i]) continue;
                        const eq = parts[i].indexOf("=");
                        const k = formDecode(eq >= 0 ? parts[i].slice(0, eq) : parts[i]);
                        const v = formDecode(eq >= 0 ? parts[i].slice(eq + 1) : "");
                        this._pairs.push([k, v]);
                    }
                }
            } else if (typeof init[Symbol.iterator] === "function" && typeof init !== "string") {
                for (const pair of init) {
                    if (!pair || typeof pair[Symbol.iterator] !== "function") {
                        throw new TypeError("Failed to construct 'URLSearchParams': parameter 1 is not a valid pair");
                    }
                    const items = Array.from(pair);
                    if (items.length !== 2) {
                        throw new TypeError("Failed to construct 'URLSearchParams': parameter 1 is not a valid pair");
                    }
                    this._pairs.push([String(items[0]), String(items[1])]);
                }
            } else if (typeof init === "object") {
                const keys = Object.keys(init);
                for (let i = 0; i < keys.length; i++) {
                    this._pairs.push([keys[i], String(init[keys[i]])]);
                }
            }
        }
        _notify() {
            if (this._url && !this._updatingUrl) {
                this._url._syncFromSearchParams();
            }
        }
        get size() {
            return this._pairs.length;
        }
        get(k) {
            const key = String(k);
            for (let i = 0; i < this._pairs.length; i++) {
                if (this._pairs[i][0] === key) return this._pairs[i][1];
            }
            return null;
        }
        getAll(k) {
            const key = String(k);
            return this._pairs.filter((p) => p[0] === key).map((p) => p[1]);
        }
        has(k, v) {
            const key = String(k);
            if (v === undefined) return this.get(key) !== null;
            const val = String(v);
            return this._pairs.some((p) => p[0] === key && p[1] === val);
        }
        set(k, v) {
            const key = String(k);
            const val = String(v);
            let found = false;
            this._pairs = this._pairs.filter((p) => {
                if (p[0] === key) {
                    if (!found) {
                        found = true;
                        p[1] = val;
                        return true;
                    }
                    return false;
                }
                return true;
            });
            if (!found) this._pairs.push([key, val]);
            this._notify();
        }
        append(k, v) {
            this._pairs.push([String(k), String(v)]);
            this._notify();
        }
        delete(k, v) {
            const key = String(k);
            if (v === undefined) {
                this._pairs = this._pairs.filter((p) => p[0] !== key);
            } else {
                const val = String(v);
                this._pairs = this._pairs.filter((p) => !(p[0] === key && p[1] === val));
            }
            this._notify();
        }
        sort() {
            this._pairs.sort((a, b) => (a[0] < b[0] ? -1 : a[0] > b[0] ? 1 : 0));
            this._notify();
        }
        keys() {
            return this._pairs.map((p) => p[0])[Symbol.iterator]();
        }
        values() {
            return this._pairs.map((p) => p[1])[Symbol.iterator]();
        }
        entries() {
            return this._pairs.map((p) => [p[0], p[1]])[Symbol.iterator]();
        }
        forEach(cb, thisArg) {
            if (typeof cb !== "function") throw new TypeError("URLSearchParams.forEach expects a function");
            for (let i = 0; i < this._pairs.length; i++) {
                cb.call(thisArg, this._pairs[i][1], this._pairs[i][0], this);
            }
        }
        toString() {
            return this._pairs.map(([k, v]) => formEncode(k) + "=" + formEncode(v)).join("&");
        }
        [Symbol.iterator]() {
            return this.entries();
        }
    }

    function defaultPort(protocol) {
        if (protocol === "http:") return "80";
        if (protocol === "https:") return "443";
        if (protocol === "ws:") return "80";
        if (protocol === "wss:") return "443";
        if (protocol === "ftp:") return "21";
        return "";
    }

    function parseUserinfo(href) {
        const m = String(href).match(/^[a-zA-Z][a-zA-Z0-9+.-]*:\/\/(?:([^/?#]*?)@)?/);
        if (!m || !m[1]) return { username: "", password: "" };
        const info = m[1];
        const colon = info.indexOf(":");
        if (colon < 0) return { username: decodeURIComponent(info), password: "" };
        return {
            username: decodeURIComponent(info.slice(0, colon)),
            password: decodeURIComponent(info.slice(colon + 1)),
        };
    }

    class URL {
        constructor(url, base) {
            const input = String(url);
            const baseStr = base === undefined || base === null ? "" : String(base);
            const raw = host.parseUrlJson(input, baseStr);
            const p = JSON.parse(raw);
            if (p.error) throw new TypeError(p.error);
            this._username = "";
            this._password = "";
            this._applyParts(p, input, baseStr);
            this._searchParams = new URLSearchParams(this._search);
            this._searchParams._url = this;
        }
        _applyParts(p, input, baseStr) {
            this._protocol = p.protocol || "";
            this._hostname = p.hostname || "";
            this._port = p.port || "";
            this._pathname = p.pathname || "/";
            this._search = p.search || "";
            this._hash = p.hash || "";
            this._origin = p.origin || "null";
            const source = (input && input.indexOf("://") >= 0) ? input : (p.href || input);
            const info = parseUserinfo(source.indexOf("://") >= 0 ? source : (baseStr || source));
            this._username = info.username;
            this._password = info.password;
            this._rebuildHref();
        }
        _hostPort() {
            let host = this._hostname;
            if (host.indexOf(":") >= 0 && host[0] !== "[") host = "[" + host + "]";
            const def = defaultPort(this._protocol);
            if (this._port && this._port !== def) return host + ":" + this._port;
            return host;
        }
        _rebuildHref() {
            let href = this._protocol;
            const hasAuthority = this._protocol !== "data:" && this._protocol !== "mailto:";
            if (hasAuthority) {
                href += "//";
                if (this._username || this._password) {
                    href += encodeURIComponent(this._username);
                    if (this._password) href += ":" + encodeURIComponent(this._password);
                    href += "@";
                }
                href += this._hostPort();
            }
            href += this._pathname || (hasAuthority ? "/" : "");
            href += this._search || "";
            href += this._hash || "";
            this._href = href;
            if (this._protocol === "http:" || this._protocol === "https:") {
                this._origin = this._protocol + "//" + this._hostPort();
            } else {
                this._origin = "null";
            }
        }
        _syncFromSearchParams() {
            const q = this._searchParams.toString();
            this._search = q ? "?" + q : "";
            this._rebuildHref();
        }
        _syncSearchParamsFromSearch() {
            this._searchParams._updatingUrl = true;
            this._searchParams._pairs = [];
            const s = this._search && this._search[0] === "?" ? this._search.slice(1) : (this._search || "");
            if (s) {
                const tmp = new URLSearchParams(s);
                this._searchParams._pairs = tmp._pairs;
            }
            this._searchParams._updatingUrl = false;
        }
        get href() { return this._href; }
        set href(v) {
            const raw = host.parseUrlJson(String(v), "");
            const p = JSON.parse(raw);
            if (p.error) throw new TypeError(p.error);
            this._applyParts(p, String(v), "");
            this._syncSearchParamsFromSearch();
        }
        get origin() { return this._origin; }
        get protocol() { return this._protocol; }
        set protocol(v) {
            let p = String(v);
            if (p && p[p.length - 1] !== ":") p += ":";
            this._protocol = p.toLowerCase();
            this._rebuildHref();
        }
        get username() { return this._username; }
        set username(v) { this._username = String(v); this._rebuildHref(); }
        get password() { return this._password; }
        set password(v) { this._password = String(v); this._rebuildHref(); }
        get host() { return this._hostPort(); }
        set host(v) {
            const s = String(v);
            if (s[0] === "[") {
                const close = s.indexOf("]");
                this._hostname = close >= 0 ? s.slice(1, close) : s;
                const rest = close >= 0 ? s.slice(close + 1) : "";
                this._port = rest[0] === ":" ? rest.slice(1) : "";
            } else {
                const colon = s.lastIndexOf(":");
                if (colon >= 0 && s.indexOf(":") === colon) {
                    this._hostname = s.slice(0, colon).toLowerCase();
                    this._port = s.slice(colon + 1);
                } else {
                    this._hostname = s.toLowerCase();
                    this._port = "";
                }
            }
            this._rebuildHref();
        }
        get hostname() { return this._hostname; }
        set hostname(v) { this._hostname = String(v).toLowerCase(); this._rebuildHref(); }
        get port() { return this._port; }
        set port(v) {
            const s = String(v);
            this._port = s === defaultPort(this._protocol) ? "" : s;
            this._rebuildHref();
        }
        get pathname() { return this._pathname; }
        set pathname(v) {
            let p = String(v);
            if (this._protocol !== "data:" && p && p[0] !== "/") p = "/" + p;
            this._pathname = p || "/";
            this._rebuildHref();
        }
        get search() { return this._search; }
        set search(v) {
            let s = String(v || "");
            if (s && s[0] !== "?") s = "?" + s;
            this._search = s === "?" ? "" : s;
            this._rebuildHref();
            this._syncSearchParamsFromSearch();
        }
        get hash() { return this._hash; }
        set hash(v) {
            let h = String(v || "");
            if (h && h[0] !== "#") h = "#" + h;
            this._hash = h === "#" ? "" : h;
            this._rebuildHref();
        }
        get searchParams() { return this._searchParams; }
        toString() { return this._href; }
        toJSON() { return this._href; }
    }

    // --- Observers ---
    class MutationObserver {
        constructor(callback) {
            if (typeof callback !== "function") throw new TypeError("MutationObserver expects a callback");
            this._callback = callback;
            this._records = [];
            this._targets = [];
        }
        observe(target, options) {
            const id = getNodeId(target);
            if (id < 0) throw new TypeError("MutationObserver.observe expects a Node");
            const opts = options && typeof options === "object" ? options : {};
            const normalized = {
                childList: !!opts.childList,
                attributes: !!opts.attributes || !!opts.attributeOldValue || !!opts.attributeFilter,
                characterData: !!opts.characterData || !!opts.characterDataOldValue,
                subtree: !!opts.subtree,
                attributeOldValue: !!opts.attributeOldValue,
                characterDataOldValue: !!opts.characterDataOldValue,
                attributeFilter: Array.isArray(opts.attributeFilter) ? opts.attributeFilter.map((n) => String(n).toLowerCase()) : null,
            };
            if (!normalized.childList && !normalized.attributes && !normalized.characterData) {
                throw new TypeError("MutationObserver.observe requires childList, attributes, or characterData");
            }
            this.disconnectTarget(id);
            this._targets.push({ id, options: normalized });
            if (mutationObservers.indexOf(this) < 0) mutationObservers.push(this);
        }
        disconnectTarget(id) {
            this._targets = this._targets.filter((t) => t.id !== id);
        }
        disconnect() {
            this._targets = [];
            this._records = [];
            const idx = mutationObservers.indexOf(this);
            if (idx >= 0) mutationObservers.splice(idx, 1);
        }
        takeRecords() {
            const out = this._records;
            this._records = [];
            return out;
        }
    }

    function scheduleObserverDelivery(observer, buildEntries) {
        if (observer._pending) return;
        observer._pending = true;
        queueMicrotaskFn(() => {
            observer._pending = false;
            if (!observer._targets.length) return;
            const entries = buildEntries();
            observer._records = observer._records.concat(entries);
            const delivered = observer.takeRecords();
            try {
                observer._callback(delivered, observer);
            } catch (err) {
                recordDispatchError(err);
            }
        });
    }

    class ResizeObserver {
        constructor(callback) {
            if (typeof callback !== "function") throw new TypeError("ResizeObserver expects a callback");
            this._callback = callback;
            this._targets = [];
            this._records = [];
            this._pending = false;
        }
        observe(target) {
            if (!target || getNodeId(target) < 0) throw new TypeError("ResizeObserver.observe expects an Element");
            if (this._targets.indexOf(target) < 0) this._targets.push(target);
            scheduleObserverDelivery(this, () => this._targets.map((el) => {
                const rect = typeof el.getBoundingClientRect === "function" ? el.getBoundingClientRect() : makeDomRect(0, 0, 0, 0);
                return {
                    target: el,
                    contentRect: rect,
                    borderBoxSize: [{ inlineSize: rect.width, blockSize: rect.height }],
                    contentBoxSize: [{ inlineSize: rect.width, blockSize: rect.height }],
                    devicePixelContentBoxSize: [{ inlineSize: rect.width, blockSize: rect.height }],
                };
            }));
        }
        unobserve(target) {
            this._targets = this._targets.filter((t) => t !== target);
        }
        disconnect() {
            this._targets = [];
            this._records = [];
        }
        takeRecords() {
            const out = this._records;
            this._records = [];
            return out;
        }
    }

    class IntersectionObserver {
        constructor(callback, options) {
            if (typeof callback !== "function") throw new TypeError("IntersectionObserver expects a callback");
            this._callback = callback;
            this._targets = [];
            this._records = [];
            this._pending = false;
            const opts = options && typeof options === "object" ? options : {};
            this.root = opts.root || null;
            this.rootMargin = opts.rootMargin ? String(opts.rootMargin) : "0px";
            this.thresholds = Array.isArray(opts.threshold) ? opts.threshold.slice() : [opts.threshold === undefined ? 0 : Number(opts.threshold)];
        }
        observe(target) {
            if (!target || getNodeId(target) < 0) throw new TypeError("IntersectionObserver.observe expects an Element");
            if (this._targets.indexOf(target) < 0) this._targets.push(target);
            scheduleObserverDelivery(this, () => this._targets.map((el) => {
                const rect = typeof el.getBoundingClientRect === "function" ? el.getBoundingClientRect() : makeDomRect(0, 0, 0, 0);
                return {
                    time: performanceNow(),
                    target: el,
                    rootBounds: null,
                    boundingClientRect: rect,
                    intersectionRect: rect,
                    isIntersecting: true,
                    intersectionRatio: 1,
                };
            }));
        }
        unobserve(target) {
            this._targets = this._targets.filter((t) => t !== target);
        }
        disconnect() {
            this._targets = [];
            this._records = [];
        }
        takeRecords() {
            const out = this._records;
            this._records = [];
            return out;
        }
    }

    // --- DOMException, TextEncoder, TextDecoder, AbortController, structuredClone ---
    class DOMException extends Error {
        constructor(message = "", name = "Error") {
            super(String(message));
            this.name = String(name);
            this.code = name === "AbortError" ? 20 : 0;
        }
    }

    function encodeUtf8Bytes(input) {
        const str = input === undefined ? "" : String(input);
        const bytes = [];
        for (let i = 0; i < str.length; i++) {
            let cp = str.charCodeAt(i);
            if (cp >= 0xd800 && cp <= 0xdbff) {
                if (i + 1 < str.length) {
                    const low = str.charCodeAt(i + 1);
                    if (low >= 0xdc00 && low <= 0xdfff) {
                        cp = 0x10000 + ((cp - 0xd800) << 10) + (low - 0xdc00);
                        i++;
                    } else {
                        cp = 0xfffd;
                    }
                } else {
                    cp = 0xfffd;
                }
            } else if (cp >= 0xdc00 && cp <= 0xdfff) {
                cp = 0xfffd;
            }
            if (cp <= 0x7f) {
                bytes.push(cp);
            } else if (cp <= 0x7ff) {
                bytes.push(0xc0 | (cp >> 6), 0x80 | (cp & 0x3f));
            } else if (cp <= 0xffff) {
                bytes.push(0xe0 | (cp >> 12), 0x80 | ((cp >> 6) & 0x3f), 0x80 | (cp & 0x3f));
            } else {
                bytes.push(
                    0xf0 | (cp >> 18),
                    0x80 | ((cp >> 12) & 0x3f),
                    0x80 | ((cp >> 6) & 0x3f),
                    0x80 | (cp & 0x3f)
                );
            }
        }
        return new Uint8Array(bytes);
    }

    class TextEncoder {
        get encoding() { return "utf-8"; }
        encode(input = "") {
            return encodeUtf8Bytes(input);
        }
        encodeInto(source, destination) {
            const s = source === undefined ? "" : String(source);
            if (!(destination instanceof Uint8Array)) {
                throw new TypeError("TextEncoder.encodeInto requires a Uint8Array destination");
            }
            let read = 0;
            let written = 0;
            for (let i = 0; i < s.length; i++) {
                const ch = s.charCodeAt(i);
                const units = (ch >= 0xd800 && ch <= 0xdbff && i + 1 < s.length && s.charCodeAt(i + 1) >= 0xdc00 && s.charCodeAt(i + 1) <= 0xdfff) ? 2 : 1;
                const chunk = encodeUtf8Bytes(s.slice(i, i + units));
                if (written + chunk.length > destination.length) break;
                destination.set(chunk, written);
                written += chunk.length;
                read += units;
                if (units === 2) i++;
            }
            return { read, written };
        }
    }

    class TextDecoder {
        constructor(label = "utf-8", options = {}) {
            const norm = String(label || "utf-8").trim().toLowerCase();
            if (norm !== "utf-8" && norm !== "utf8" && norm !== "unicode-1-1-utf-8") {
                this._encoding = norm;
            } else {
                this._encoding = "utf-8";
            }
            this._fatal = !!(options && options.fatal);
            this._ignoreBOM = !!(options && options.ignoreBOM);
        }
        get encoding() { return this._encoding; }
        get fatal() { return this._fatal; }
        get ignoreBOM() { return this._ignoreBOM; }
        decode(input) {
            if (input === undefined || input === null) return "";
            let bytes;
            if (input instanceof ArrayBuffer) {
                bytes = new Uint8Array(input);
            } else if (ArrayBuffer.isView(input)) {
                bytes = new Uint8Array(input.buffer, input.byteOffset, input.byteLength);
            } else {
                throw new TypeError("TextDecoder.decode expects an ArrayBuffer or ArrayBufferView");
            }
            let i = 0;
            if (!this._ignoreBOM && bytes.length >= 3 && bytes[0] === 0xef && bytes[1] === 0xbb && bytes[2] === 0xbf) {
                i = 3;
            }
            let out = "";
            while (i < bytes.length) {
                const b0 = bytes[i++];
                if (b0 <= 0x7f) {
                    out += String.fromCharCode(b0);
                } else if ((b0 & 0xe0) === 0xc0) {
                    if (i >= bytes.length) {
                        if (this._fatal) throw new TypeError("Invalid UTF-8 sequence");
                        out += "\ufffd";
                        break;
                    }
                    const b1 = bytes[i++];
                    if ((b1 & 0xc0) !== 0x80) {
                        if (this._fatal) throw new TypeError("Invalid UTF-8 sequence");
                        out += "\ufffd";
                        i--;
                        continue;
                    }
                    const cp = ((b0 & 0x1f) << 6) | (b1 & 0x3f);
                    if (cp < 0x80) {
                        if (this._fatal) throw new TypeError("Overlong UTF-8 sequence");
                        out += "\ufffd";
                    } else {
                        out += String.fromCharCode(cp);
                    }
                } else if ((b0 & 0xf0) === 0xe0) {
                    if (i + 1 >= bytes.length) {
                        if (this._fatal) throw new TypeError("Invalid UTF-8 sequence");
                        out += "\ufffd";
                        break;
                    }
                    const b1 = bytes[i++];
                    const b2 = bytes[i++];
                    if ((b1 & 0xc0) !== 0x80 || (b2 & 0xc0) !== 0x80) {
                        if (this._fatal) throw new TypeError("Invalid UTF-8 sequence");
                        out += "\ufffd";
                        continue;
                    }
                    const cp = ((b0 & 0x0f) << 12) | ((b1 & 0x3f) << 6) | (b2 & 0x3f);
                    if (cp < 0x800 || (cp >= 0xd800 && cp <= 0xdfff)) {
                        if (this._fatal) throw new TypeError("Invalid UTF-8 code point");
                        out += "\ufffd";
                    } else {
                        out += String.fromCharCode(cp);
                    }
                } else if ((b0 & 0xf8) === 0xf0) {
                    if (i + 2 >= bytes.length) {
                        if (this._fatal) throw new TypeError("Invalid UTF-8 sequence");
                        out += "\ufffd";
                        break;
                    }
                    const b1 = bytes[i++];
                    const b2 = bytes[i++];
                    const b3 = bytes[i++];
                    if ((b1 & 0xc0) !== 0x80 || (b2 & 0xc0) !== 0x80 || (b3 & 0xc0) !== 0x80) {
                        if (this._fatal) throw new TypeError("Invalid UTF-8 sequence");
                        out += "\ufffd";
                        continue;
                    }
                    const cp = ((b0 & 0x07) << 18) | ((b1 & 0x3f) << 12) | ((b2 & 0x3f) << 6) | (b3 & 0x3f);
                    if (cp < 0x10000 || cp > 0x10ffff) {
                        if (this._fatal) throw new TypeError("Invalid UTF-8 code point");
                        out += "\ufffd";
                    } else {
                        const off = cp - 0x10000;
                        out += String.fromCharCode(0xd800 + (off >> 10), 0xdc00 + (off & 0x3ff));
                    }
                } else {
                    if (this._fatal) throw new TypeError("Invalid UTF-8 lead byte");
                    out += "\ufffd";
                }
            }
            return out;
        }
    }

    class AbortSignal {
        constructor() {
            this.aborted = false;
            this.reason = undefined;
            this.onabort = null;
            this._listeners = [];
        }
        addEventListener(type, fn, options) {
            if (String(type) !== "abort" || typeof fn !== "function") return;
            this._listeners.push({ fn, once: !!(options && options.once) });
        }
        removeEventListener(type, fn) {
            if (String(type) !== "abort") return;
            this._listeners = this._listeners.filter((e) => e.fn !== fn);
        }
        dispatchEvent(ev) {
            if (!ev || ev.type !== "abort") return true;
            if (typeof this.onabort === "function") {
                try { this.onabort.call(this, ev); } catch (e) { console.error(String(e)); }
            }
            const list = this._listeners.slice();
            this._listeners = this._listeners.filter((e) => !e.once);
            for (let i = 0; i < list.length; i++) {
                try { list[i].fn.call(this, ev); } catch (e) { console.error(String(e)); }
            }
            return true;
        }
        throwIfAborted() {
            if (this.aborted) {
                throw this.reason !== undefined
                    ? this.reason
                    : new DOMException("The operation was aborted.", "AbortError");
            }
        }
        _triggerAbort(reason) {
            if (this.aborted) return;
            this.aborted = true;
            this.reason = reason !== undefined
                ? reason
                : new DOMException("The operation was aborted.", "AbortError");
            const ev = new Event("abort");
            ev.target = this;
            ev.currentTarget = this;
            this.dispatchEvent(ev);
        }
        static abort(reason) {
            const sig = new AbortSignal();
            sig._triggerAbort(reason);
            return sig;
        }
        static timeout(ms) {
            const sig = new AbortSignal();
            setTimeoutFn(() => {
                sig._triggerAbort(new DOMException("The operation timed out.", "TimeoutError"));
            }, Math.max(0, Number(ms) || 0));
            return sig;
        }
        static any(signals) {
            const out = new AbortSignal();
            const list = Array.from(signals || []);
            for (let i = 0; i < list.length; i++) {
                const s = list[i];
                if (!s) continue;
                if (s.aborted) {
                    out._triggerAbort(s.reason);
                    return out;
                }
                if (typeof s.addEventListener === "function") {
                    s.addEventListener("abort", () => out._triggerAbort(s.reason), { once: true });
                }
            }
            return out;
        }
    }

    class AbortController {
        constructor() {
            this.signal = new AbortSignal();
        }
        abort(reason) {
            this.signal._triggerAbort(reason);
        }
    }

    function structuredCloneFn(value, seen = new WeakMap()) {
        if (value === null || typeof value !== "object") return value;
        if (seen.has(value)) return seen.get(value);
        if (value instanceof Date) return new Date(value.getTime());
        if (value instanceof RegExp) return new RegExp(value.source, value.flags);
        if (value instanceof ArrayBuffer) return value.slice(0);
        if (ArrayBuffer.isView(value)) {
            if (value instanceof DataView) {
                return new DataView(value.buffer.slice(value.byteOffset, value.byteOffset + value.byteLength));
            }
            return new value.constructor(value.buffer.slice(value.byteOffset, value.byteOffset + value.byteLength));
        }
        if (value instanceof Map) {
            const out = new Map();
            seen.set(value, out);
            value.forEach((v, k) => out.set(structuredCloneFn(k, seen), structuredCloneFn(v, seen)));
            return out;
        }
        if (value instanceof Set) {
            const out = new Set();
            seen.set(value, out);
            value.forEach((v) => out.add(structuredCloneFn(v, seen)));
            return out;
        }
        if (Array.isArray(value)) {
            const out = new Array(value.length);
            seen.set(value, out);
            for (let i = 0; i < value.length; i++) out[i] = structuredCloneFn(value[i], seen);
            return out;
        }
        const out = {};
        seen.set(value, out);
        const keys = Object.keys(value);
        for (let i = 0; i < keys.length; i++) {
            const k = keys[i];
            out[k] = structuredCloneFn(value[k], seen);
        }
        return out;
    }

    // --- In-memory IndexedDB (Dexie/localforage/idb compatible, strictly zero-disk) ---
    function idbCmp(a, b) {
        if (a === b) return 0;
        if (a === undefined) return -1;
        if (b === undefined) return 1;
        if (a === null) return -1;
        if (b === null) return 1;
        const ta = typeof a;
        const tb = typeof b;
        if (ta === tb && (ta === "number" || ta === "string")) return a < b ? -1 : 1;
        if (a instanceof Date && b instanceof Date) return a.getTime() === b.getTime() ? 0 : (a.getTime() < b.getTime() ? -1 : 1);
        const sa = String(a);
        const sb = String(b);
        return sa === sb ? 0 : (sa < sb ? -1 : 1);
    }

    function makeDOMStringList(items) {
        const arr = items.slice();
        arr.contains = function (v) { return arr.indexOf(String(v)) !== -1; };
        arr.item = function (i) { return i >= 0 && i < arr.length ? arr[i] : null; };
        return arr;
    }

    class IDBKeyRange {
        constructor(lower, upper, lowerOpen, upperOpen) {
            this.lower = lower;
            this.upper = upper;
            this.lowerOpen = !!lowerOpen;
            this.upperOpen = !!upperOpen;
        }
        includes(key) {
            if (this.lower !== undefined) {
                const c = idbCmp(key, this.lower);
                if (this.lowerOpen ? c <= 0 : c < 0) return false;
            }
            if (this.upper !== undefined) {
                const c = idbCmp(key, this.upper);
                if (this.upperOpen ? c >= 0 : c > 0) return false;
            }
            return true;
        }
        static only(v) { return new IDBKeyRange(v, v, false, false); }
        static lowerBound(lower, open = false) { return new IDBKeyRange(lower, undefined, !!open, true); }
        static upperBound(upper, open = false) { return new IDBKeyRange(undefined, upper, true, !!open); }
        static bound(lower, upper, lowerOpen = false, upperOpen = false) {
            return new IDBKeyRange(lower, upper, !!lowerOpen, !!upperOpen);
        }
    }

    class IDBEventTarget {
        constructor() { this._idbListeners = new Map(); }
        addEventListener(type, fn) {
            if (typeof fn !== "function") return;
            const k = String(type);
            if (!this._idbListeners.has(k)) this._idbListeners.set(k, []);
            this._idbListeners.get(k).push(fn);
        }
        removeEventListener(type, fn) {
            const k = String(type);
            const list = this._idbListeners.get(k);
            if (!list) return;
            this._idbListeners.set(k, list.filter((f) => f !== fn));
        }
        dispatchEvent(ev) {
            const type = ev && ev.type ? String(ev.type) : "";
            const prop = this["on" + type];
            if (typeof prop === "function") {
                try { prop.call(this, ev); } catch (e) { console.error(String(e)); }
            }
            const list = (this._idbListeners.get(type) || []).slice();
            for (let i = 0; i < list.length; i++) {
                try { list[i].call(this, ev); } catch (e) { console.error(String(e)); }
            }
            return true;
        }
    }

    class IDBRequest extends IDBEventTarget {
        constructor(source, transaction) {
            super();
            this.source = source || null;
            this.transaction = transaction || null;
            this.result = undefined;
            this.error = null;
            this.readyState = "pending";
            this.onsuccess = null;
            this.onerror = null;
        }
        _succeed(val) {
            this.result = val;
            this.readyState = "done";
            const ev = new Event("success");
            ev.target = this;
            ev.currentTarget = this;
            this.dispatchEvent(ev);
        }
    }

    class IDBOpenDBRequest extends IDBRequest {
        constructor() {
            super(null, null);
            this.onupgradeneeded = null;
            this.onblocked = null;
        }
    }

    function idbKeyFromValue(val, keyPath) {
        if (!keyPath) return undefined;
        if (Array.isArray(keyPath)) return keyPath.map((kp) => idbKeyFromValue(val, kp));
        const parts = String(keyPath).split(".");
        let cur = val;
        for (let i = 0; i < parts.length; i++) {
            if (cur === null || cur === undefined) return undefined;
            cur = cur[parts[i]];
        }
        return cur;
    }

    function idbMatchEntries(storeData, query) {
        const entries = Array.from(storeData.entries());
        entries.sort((a, b) => idbCmp(a[0], b[0]));
        if (query === undefined || query === null) return entries;
        if (query instanceof IDBKeyRange) return entries.filter((e) => query.includes(e[0]));
        return entries.filter((e) => idbCmp(e[0], query) === 0);
    }

    function idbMakeIndex(storeData, name, keyPath, opts) {
        const idx = {
            name,
            keyPath,
            unique: !!(opts && opts.unique),
            multiEntry: !!(opts && opts.multiEntry),
            get(query) {
                const req = new IDBRequest(idx, null);
                const match = idbMatchEntries(storeData, undefined).find((e) => {
                    const k = idbKeyFromValue(e[1], keyPath);
                    return query instanceof IDBKeyRange ? query.includes(k) : idbCmp(k, query) === 0;
                });
                queueMicrotaskFn(() => req._succeed(match ? structuredCloneFn(match[1]) : undefined));
                return req;
            },
            getAll(query, count) {
                const req = new IDBRequest(idx, null);
                let vals = idbMatchEntries(storeData, undefined)
                    .filter((e) => {
                        if (query === undefined || query === null) return true;
                        const k = idbKeyFromValue(e[1], keyPath);
                        return query instanceof IDBKeyRange ? query.includes(k) : idbCmp(k, query) === 0;
                    })
                    .map((e) => structuredCloneFn(e[1]));
                if (typeof count === "number" && count >= 0) vals = vals.slice(0, count);
                queueMicrotaskFn(() => req._succeed(vals));
                return req;
            },
            getAllKeys(query, count) {
                const req = new IDBRequest(idx, null);
                let keys = idbMatchEntries(storeData, undefined)
                    .filter((e) => {
                        if (query === undefined || query === null) return true;
                        const k = idbKeyFromValue(e[1], keyPath);
                        return query instanceof IDBKeyRange ? query.includes(k) : idbCmp(k, query) === 0;
                    })
                    .map((e) => e[0]);
                if (typeof count === "number" && count >= 0) keys = keys.slice(0, count);
                queueMicrotaskFn(() => req._succeed(keys));
                return req;
            },
            count(query) {
                const req = new IDBRequest(idx, null);
                const n = idbMatchEntries(storeData, undefined).filter((e) => {
                    if (query === undefined || query === null) return true;
                    const k = idbKeyFromValue(e[1], keyPath);
                    return query instanceof IDBKeyRange ? query.includes(k) : idbCmp(k, query) === 0;
                }).length;
                queueMicrotaskFn(() => req._succeed(n));
                return req;
            },
            openCursor() {
                const req = new IDBRequest(idx, null);
                queueMicrotaskFn(() => req._succeed(null));
                return req;
                },
            };
        return idx;
    }

    function idbMakeObjectStore(meta, tx) {
        const store = {
            name: meta.name,
            keyPath: meta.keyPath,
            autoIncrement: !!meta.autoIncrement,
            transaction: tx || null,
            get indexNames() { return makeDOMStringList(Array.from(meta.indexes.keys())); },
            createIndex(name, keyPath, opts) {
                const idx = idbMakeIndex(meta.data, String(name), keyPath, opts);
                meta.indexes.set(String(name), idx);
                return idx;
            },
            deleteIndex(name) { meta.indexes.delete(String(name)); },
            index(name) {
                const idx = meta.indexes.get(String(name));
                if (!idx) throw new DOMException("Index not found: " + name, "NotFoundError");
                return idx;
            },
            put(value, key) {
                const req = new IDBRequest(store, tx);
                let k = key;
                if (k === undefined && meta.keyPath) k = idbKeyFromValue(value, meta.keyPath);
                if (k === undefined && meta.autoIncrement) k = ++meta.nextKey;
                if (k === undefined) k = String(++meta.nextKey);
                if (typeof k === "number" && k >= meta.nextKey) meta.nextKey = k;
                meta.data.set(k, structuredCloneFn(value));
                queueMicrotaskFn(() => req._succeed(k));
                return req;
            },
            add(value, key) { return store.put(value, key); },
            get(query) {
                const req = new IDBRequest(store, tx);
                const matches = idbMatchEntries(meta.data, query);
                const out = matches.length > 0 ? structuredCloneFn(matches[0][1]) : undefined;
                queueMicrotaskFn(() => req._succeed(out));
                return req;
            },
            getKey(query) {
                const req = new IDBRequest(store, tx);
                const matches = idbMatchEntries(meta.data, query);
                queueMicrotaskFn(() => req._succeed(matches.length > 0 ? matches[0][0] : undefined));
                return req;
            },
            getAll(query, count) {
                const req = new IDBRequest(store, tx);
                let vals = idbMatchEntries(meta.data, query).map((e) => structuredCloneFn(e[1]));
                if (typeof count === "number" && count >= 0) vals = vals.slice(0, count);
                queueMicrotaskFn(() => req._succeed(vals));
                return req;
            },
            getAllKeys(query, count) {
                const req = new IDBRequest(store, tx);
                let keys = idbMatchEntries(meta.data, query).map((e) => e[0]);
                if (typeof count === "number" && count >= 0) keys = keys.slice(0, count);
                queueMicrotaskFn(() => req._succeed(keys));
                return req;
            },
            count(query) {
                const req = new IDBRequest(store, tx);
                const n = idbMatchEntries(meta.data, query).length;
                queueMicrotaskFn(() => req._succeed(n));
                return req;
            },
            delete(query) {
                const req = new IDBRequest(store, tx);
                const matches = idbMatchEntries(meta.data, query);
                for (let i = 0; i < matches.length; i++) meta.data.delete(matches[i][0]);
                queueMicrotaskFn(() => req._succeed(undefined));
                return req;
            },
            clear() {
                const req = new IDBRequest(store, tx);
                meta.data.clear();
                queueMicrotaskFn(() => req._succeed(undefined));
                return req;
            },
            openCursor(query) {
                const req = new IDBRequest(store, tx);
                const entries = idbMatchEntries(meta.data, query);
                let pos = 0;
                function emit() {
                    if (pos >= entries.length) {
                        req._succeed(null);
                        return;
                    }
                    const [k, v] = entries[pos];
                    req._succeed({
                        key: k,
                        primaryKey: k,
                        value: structuredCloneFn(v),
                        continue() { pos++; queueMicrotaskFn(emit); },
                        advance(n) { pos += Math.max(1, n | 0); queueMicrotaskFn(emit); },
                    });
                }
                queueMicrotaskFn(emit);
                return req;
            },
            openKeyCursor(query) { return store.openCursor(query); },
        };
        return store;
    }

    const idbDatabases = new Map();
    const indexedDBObj = {
        cmp: idbCmp,
        open(name, version) {
            const dbName = String(name);
            const req = new IDBOpenDBRequest();
            let dbMeta = idbDatabases.get(dbName);
            const isNew = !dbMeta;
            const oldVersion = dbMeta ? dbMeta.version : 0;
            const targetVersion = version !== undefined ? Number(version) : (dbMeta ? dbMeta.version : 1);
            if (!dbMeta) {
                dbMeta = { name: dbName, version: targetVersion, stores: new Map() };
                idbDatabases.set(dbName, dbMeta);
            }
            const needsUpgrade = isNew || targetVersion > oldVersion;
            const db = new IDBDatabase();
            db.name = dbName;
            db.version = needsUpgrade ? targetVersion : dbMeta.version;
            Object.defineProperty(db, "objectStoreNames", {
                get() { return makeDOMStringList(Array.from(dbMeta.stores.keys())); },
            });
            db.createObjectStore = function (storeName, opts) {
                const sName = String(storeName);
                const meta = {
                    name: sName,
                    keyPath: opts && opts.keyPath !== undefined ? opts.keyPath : null,
                    autoIncrement: !!(opts && opts.autoIncrement),
                    nextKey: 0,
                    data: new Map(),
                    indexes: new Map(),
                };
                dbMeta.stores.set(sName, meta);
                return idbMakeObjectStore(meta, null);
            };
            db.deleteObjectStore = function (storeName) { dbMeta.stores.delete(String(storeName)); };
            db.close = function () {};
            db.transaction = function (storeNames, mode = "readonly") {
                const names = Array.isArray(storeNames) ? storeNames.map(String) : [String(storeNames)];
                const tx = new IDBTransaction();
                tx.db = db;
                tx.mode = String(mode);
                tx.error = null;
                tx.objectStoreNames = makeDOMStringList(names);
                tx.oncomplete = null;
                tx.onerror = null;
                tx.onabort = null;
                tx.objectStore = function (sName) {
                    const meta = dbMeta.stores.get(String(sName));
                    if (!meta) throw new DOMException("Object store not found: " + sName, "NotFoundError");
                    return idbMakeObjectStore(meta, tx);
                };
                tx.abort = function () {
                    const ev = new Event("abort");
                    ev.target = tx;
                    tx.dispatchEvent(ev);
                };
                tx.commit = function () {};
                queueMicrotaskFn(() => {
                    queueMicrotaskFn(() => {
                        const ev = new Event("complete");
                        ev.target = tx;
                        tx.dispatchEvent(ev);
                    });
                });
                return tx;
            };
            queueMicrotaskFn(() => {
                if (needsUpgrade) {
                    dbMeta.version = targetVersion;
                    db.version = targetVersion;
                    const upTx = new IDBTransaction();
                    upTx.db = db;
                    upTx.mode = "versionchange";
                    upTx.error = null;
                    Object.defineProperty(upTx, "objectStoreNames", {
                        get() { return makeDOMStringList(Array.from(dbMeta.stores.keys())); },
                    });
                    upTx.oncomplete = null;
                    upTx.onerror = null;
                    upTx.onabort = null;
                    upTx.objectStore = function (sName) {
                        const meta = dbMeta.stores.get(String(sName));
                        if (!meta) throw new DOMException("Object store not found: " + sName, "NotFoundError");
                        return idbMakeObjectStore(meta, upTx);
                    };
                    upTx.abort = function () {};
                    upTx.commit = function () {};
                    req.transaction = upTx;
                    const upEv = new Event("upgradeneeded");
                    upEv.oldVersion = oldVersion;
                    upEv.newVersion = targetVersion;
                    upEv.target = req;
                    req.result = db;
                    req.readyState = "done";
                    req.dispatchEvent(upEv);
                    req.transaction = null;
                }
                req._succeed(db);
            });
            return req;
        },
        deleteDatabase(name) {
            const dbName = String(name);
            const existed = idbDatabases.delete(dbName);
            const req = new IDBOpenDBRequest();
            queueMicrotaskFn(() => req._succeed(existed ? undefined : undefined));
            return req;
        },
        databases() {
            return Promise.resolve(
                Array.from(idbDatabases.values()).map((d) => ({ name: d.name, version: d.version }))
            );
        },
    };

    class IDBFactory {}
    class IDBDatabase extends IDBEventTarget {}
    class IDBTransaction extends IDBEventTarget {}
    class IDBObjectStore {}
    class IDBIndex {}
    class IDBCursor {}
    class IDBCursorWithValue extends IDBCursor {}
    class IDBVersionChangeEvent extends Event {
        constructor(type, init = {}) {
            super(type, init);
            this.oldVersion = init.oldVersion || 0;
            this.newVersion = init.newVersion === undefined ? null : init.newVersion;
        }
    }
    class DOMStringList {}

    class ErrorEvent extends Event {
        constructor(type, init = {}) {
            super(type, init);
            this.message = init.message === undefined ? "" : String(init.message);
            this.filename = init.filename === undefined ? "" : String(init.filename);
            this.lineno = init.lineno | 0;
            this.colno = init.colno | 0;
            this.error = init.error;
        }
    }

    function formatErrMsg(err) {
        const msg = err && err.message
            ? (err.name ? err.name + ": " + err.message : String(err.message))
            : String(err);
        return err && err.stack ? msg + "\n" + String(err.stack) : msg;
    }

    function reportErrorFn(err) {
        const formatted = formatErrMsg(err);
        console.error(formatted);
        try {
            const ev = new ErrorEvent("error", { message: formatted, error: err });
            dispatchOnKey(-1, ev);
        } catch (_e) {}
    }

    class MessageChannel {
        constructor() {
            const makePort = () => ({
                onmessage: null,
                _peer: null,
                _listeners: [],
                addEventListener(type, fn) {
                    if (String(type) === "message" && typeof fn === "function") this._listeners.push(fn);
                },
                removeEventListener(type, fn) {
                    if (String(type) === "message") this._listeners = this._listeners.filter((f) => f !== fn);
                },
                start() {},
                close() { this._peer = null; },
                postMessage(data) {
                    const peer = this._peer;
                    if (!peer) return;
                    setTimeoutFn(() => {
                        const ev = { type: "message", data, target: peer, currentTarget: peer };
                        if (typeof peer.onmessage === "function") {
                            try { peer.onmessage.call(peer, ev); } catch (e) { reportErrorFn(e); }
                        }
                        const list = peer._listeners.slice();
                        for (let i = 0; i < list.length; i++) {
                            try { list[i].call(peer, ev); } catch (e) { reportErrorFn(e); }
                        }
                    }, 0);
                },
            });
            this.port1 = makePort();
            this.port2 = makePort();
            this.port1._peer = this.port2;
            this.port2._peer = this.port1;
        }
    }

    class EventTarget extends IDBEventTarget {}

    class MouseEvent extends Event {
        constructor(type, init = {}) {
            super(type, init);
            this.clientX = Number(init.clientX) || 0;
            this.clientY = Number(init.clientY) || 0;
            this.button = init.button | 0;
            this.buttons = init.buttons | 0;
            this.ctrlKey = !!init.ctrlKey;
            this.shiftKey = !!init.shiftKey;
            this.altKey = !!init.altKey;
            this.metaKey = !!init.metaKey;
        }
    }

    class PointerEvent extends MouseEvent {
        constructor(type, init = {}) {
            super(type, init);
            this.pointerId = init.pointerId | 0;
            this.pointerType = init.pointerType === undefined ? "" : String(init.pointerType);
            this.isPrimary = init.isPrimary === undefined ? true : !!init.isPrimary;
        }
    }

    class KeyboardEvent extends Event {
        constructor(type, init = {}) {
            super(type, init);
            this.key = init.key === undefined ? "" : String(init.key);
            this.code = init.code === undefined ? "" : String(init.code);
            this.keyCode = init.keyCode | 0;
            this.ctrlKey = !!init.ctrlKey;
            this.shiftKey = !!init.shiftKey;
            this.altKey = !!init.altKey;
            this.metaKey = !!init.metaKey;
        }
    }

    class FocusEvent extends Event {
        constructor(type, init = {}) {
            super(type, init);
            this.relatedTarget = init.relatedTarget || null;
        }
    }

    class InputEvent extends Event {
        constructor(type, init = {}) {
            super(type, init);
            this.data = init.data === undefined ? null : String(init.data);
            this.inputType = init.inputType === undefined ? "" : String(init.inputType);
        }
    }

    const broadcastChannels = new Map();
    class BroadcastChannel extends IDBEventTarget {
        constructor(name) {
            super();
            this.name = String(name);
            this.onmessage = null;
            this.onmessageerror = null;
            this._closed = false;
            if (!broadcastChannels.has(this.name)) broadcastChannels.set(this.name, new Set());
            broadcastChannels.get(this.name).add(this);
        }
        postMessage(message) {
            if (this._closed) throw new DOMException("Channel is closed", "InvalidStateError");
            const peers = broadcastChannels.get(this.name);
            if (!peers) return;
            const cloned = structuredCloneFn(message);
            setTimeoutFn(() => {
                peers.forEach((peer) => {
                    if (peer === this || peer._closed) return;
                    const ev = new Event("message");
                    ev.data = cloned;
                    ev.origin = locationObj.origin;
                    ev.target = peer;
                    ev.currentTarget = peer;
                    peer.dispatchEvent(ev);
                });
            }, 0);
        }
        close() {
            this._closed = true;
            const peers = broadcastChannels.get(this.name);
            if (peers) peers.delete(this);
        }
    }

    // --- Wire global window object ---
    const windowObj = globalThis;
    windowObj.window = windowObj;
    windowObj.self = windowObj;
    windowObj.document = documentObj;
    windowObj.location = locationObj;
    windowObj.navigator = navigatorObj;
    windowObj.history = historyObj;
    windowObj.localStorage = localStorageObj;
    windowObj.sessionStorage = sessionStorageObj;
    windowObj.indexedDB = indexedDBObj;
    windowObj.IDBFactory = IDBFactory;
    windowObj.IDBDatabase = IDBDatabase;
    windowObj.IDBTransaction = IDBTransaction;
    windowObj.IDBObjectStore = IDBObjectStore;
    windowObj.IDBIndex = IDBIndex;
    windowObj.IDBCursor = IDBCursor;
    windowObj.IDBCursorWithValue = IDBCursorWithValue;
    windowObj.IDBKeyRange = IDBKeyRange;
    windowObj.IDBRequest = IDBRequest;
    windowObj.IDBOpenDBRequest = IDBOpenDBRequest;
    windowObj.IDBVersionChangeEvent = IDBVersionChangeEvent;
    windowObj.DOMStringList = DOMStringList;
    Object.setPrototypeOf(indexedDBObj, IDBFactory.prototype);
    windowObj.console = consoleObj;
    windowObj.EventTarget = EventTarget;
    windowObj.Event = Event;
    windowObj.MouseEvent = MouseEvent;
    windowObj.PointerEvent = PointerEvent;
    windowObj.KeyboardEvent = KeyboardEvent;
    windowObj.FocusEvent = FocusEvent;
    windowObj.InputEvent = InputEvent;
    windowObj.BroadcastChannel = BroadcastChannel;
    windowObj.CustomEvent = CustomEvent;
    windowObj.PopStateEvent = PopStateEvent;
    windowObj.ErrorEvent = ErrorEvent;
    windowObj.reportError = reportErrorFn;
    windowObj.MessageChannel = MessageChannel;
    windowObj.innerWidth = 1024;
    windowObj.innerHeight = 768;
    windowObj.outerWidth = 1024;
    windowObj.outerHeight = 768;
    windowObj.devicePixelRatio = 1;
    windowObj.screen = { width: 1024, height: 768, availWidth: 1024, availHeight: 768, colorDepth: 24, pixelDepth: 24 };
    windowObj.visualViewport = { width: 1024, height: 768, offsetLeft: 0, offsetTop: 0, pageLeft: 0, pageTop: 0, scale: 1, addEventListener() {}, removeEventListener() {} };
    windowObj.DOMException = DOMException;
    windowObj.TextEncoder = TextEncoder;
    windowObj.TextDecoder = TextDecoder;
    windowObj.AbortSignal = AbortSignal;
    windowObj.AbortController = AbortController;
    windowObj.structuredClone = structuredCloneFn;
    windowObj.Element = Element;
    windowObj.ShadowRoot = ShadowRoot;
    windowObj.Node = NodeBase;
    windowObj.Text = TextNode;
    windowObj.setTimeout = setTimeoutFn;
    windowObj.clearTimeout = clearTimerFn;
    windowObj.setInterval = setIntervalFn;
    windowObj.clearInterval = clearTimerFn;
    windowObj.queueMicrotask = queueMicrotaskFn;
    windowObj.requestAnimationFrame = requestAnimationFrameFn;
    windowObj.cancelAnimationFrame = cancelAnimationFrameFn;
    windowObj.performance = performanceObj;
    windowObj.fetch = fetchFn;
    windowObj.XMLHttpRequest = XMLHttpRequest;
    windowObj.Intl = IntlObj;
    windowObj.matchMedia = matchMediaFn;
    windowObj.getComputedStyle = getComputedStyleFn;
    windowObj.crypto = cryptoObj;
    class HTMLIFrameElement extends Element {}
    class HTMLInputElement extends Element {}
    class HTMLTextAreaElement extends Element {}
    class HTMLSelectElement extends Element {}
    class HTMLButtonElement extends Element {}
    class HTMLFormElement extends Element {}
    class HTMLAnchorElement extends Element {}
    class HTMLImageElement extends Element {}
    class HTMLCanvasElement extends Element {}
    class HTMLVideoElement extends Element {}
    class HTMLAudioElement extends Element {}
    class HTMLStyleElement extends Element {}
    class HTMLLinkElement extends Element {}
    class SVGElement extends Element {}
    class Audio extends IDBEventTarget {
        constructor(src) {
            super();
            this.src = src === undefined || src === null ? "" : String(src);
            this.volume = 1;
            this.muted = false;
            this.loop = false;
            this.autoplay = false;
            this.preload = "auto";
            this.paused = true;
            this.ended = false;
            this.currentTime = 0;
            this.duration = NaN;
            this.readyState = 0;
            this.crossOrigin = null;
        }
        play() { this.paused = false; return Promise.resolve(); }
        pause() { this.paused = true; }
        load() {}
        canPlayType() { return ""; }
        cloneNode() { return new Audio(this.src); }
    }
    class Image extends IDBEventTarget {
        constructor(width, height) {
            super();
            this._src = "";
            this.width = width === undefined ? 0 : Number(width) || 0;
            this.height = height === undefined ? 0 : Number(height) || 0;
            this.naturalWidth = this.width;
            this.naturalHeight = this.height;
            this.complete = true;
            this.crossOrigin = null;
            this.decoding = "auto";
            this.onload = null;
            this.onerror = null;
        }
        get src() { return this._src; }
        set src(v) { this._src = v === undefined || v === null ? "" : String(v); }
        decode() { return Promise.resolve(); }
    }
    windowObj.Audio = Audio;
    windowObj.Image = Image;
    documentObj.fonts = {
        ready: Promise.resolve(),
        status: "loaded",
        load() { return Promise.resolve([]); },
        add() {},
        delete() {},
        clear() {},
        check() { return true; },
        addEventListener() {},
        removeEventListener() {},
    };
    windowObj.HTMLScriptElement = Element;
    windowObj.HTMLElement = Element;
    windowObj.HTMLIFrameElement = HTMLIFrameElement;
    windowObj.HTMLInputElement = HTMLInputElement;
    windowObj.HTMLTextAreaElement = HTMLTextAreaElement;
    windowObj.HTMLSelectElement = HTMLSelectElement;
    windowObj.HTMLButtonElement = HTMLButtonElement;
    windowObj.HTMLFormElement = HTMLFormElement;
    windowObj.HTMLAnchorElement = HTMLAnchorElement;
    windowObj.HTMLImageElement = HTMLImageElement;
    windowObj.HTMLCanvasElement = HTMLCanvasElement;
    windowObj.HTMLVideoElement = HTMLVideoElement;
    windowObj.HTMLAudioElement = HTMLAudioElement;
    windowObj.HTMLStyleElement = HTMLStyleElement;
    windowObj.HTMLLinkElement = HTMLLinkElement;
    windowObj.SVGElement = SVGElement;
    windowObj.defaultView = windowObj;
    documentObj.defaultView = windowObj;
    windowObj.btoa = btoaFn;
    windowObj.atob = atobFn;
    windowObj.URL = URL;
    windowObj.URLSearchParams = URLSearchParams;
    windowObj.MutationObserver = MutationObserver;
    windowObj.ResizeObserver = ResizeObserver;
    windowObj.IntersectionObserver = IntersectionObserver;
    windowObj.addEventListener = function (type, fn, options) {
        addListener(-1, String(type), fn, options);
    };
    windowObj.removeEventListener = function (type, fn) {
        removeListener(-1, String(type), fn);
    };
    windowObj.dispatchEvent = function (ev) {
        return dispatchOnKey(-1, ev);
    };

    // --- Private Rust-only control handle (never exposed on globalThis) ---
    return {
        dispatchEvent(targetKey, eventType, bubbles, cancelable) {
            lastDispatchError = null;
            const ev = new Event(String(eventType), { bubbles: !!bubbles, cancelable: !!cancelable });
            const notCancelled = dispatchOnKey(targetKey | 0, ev);
            if (lastDispatchError) {
                const err = lastDispatchError;
                lastDispatchError = null;
                throw new Error(err);
            }
            return notCancelled;
        },
        invokeTimer(timerId) {
            const entry = timers.get(timerId);
            if (!entry) return;
            if (!entry.interval) timers.delete(timerId);
            try {
                entry.fn.apply(windowObj, entry.args);
            } catch (err) {
                const msg = err && err.message
                    ? (err.name ? err.name + ": " + err.message : String(err.message))
                    : String(err);
                console.error(err && err.stack ? msg + "\n" + String(err.stack) : msg);
            }
        },
    };
})
