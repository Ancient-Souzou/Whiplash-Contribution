// The VIper menu movie: draws a `viper::menu::View` in the style of the game's own menus. VIper
// calls `root.viper_set(...)` whenever the view changes and `root.viper_hide()` when the menu
// closes; the game draws the movie every frame by itself.
//
// Build: ./build.sh (needs Haxe 4); the output is committed as menu.swf. Preview with sample data:
// ./build.sh -D viper_preview_main (or _spawn), then open menu.swf in any SWF player.

import flash.display.Shape;
import flash.display.Sprite;
import flash.text.Font;
import flash.text.TextField;
import flash.text.TextFieldAutoSize;
import flash.text.TextFormat;
import flash.text.TextFormatAlign;

@:font("DejaVuSans.ttf", "\u0020-\u007E\u00A0-\u00FF\u2026\u203A")
class MenuFont extends Font {}

@:font("DejaVuSans-Bold.ttf", "\u0020-\u007E\u00A0-\u00FF\u2026\u203A")
class MenuFontBold extends Font {}

class MenuView extends Sprite {
	// Layout, in stage pixels (the stage is 1920x1080).
	static inline var X = 72.0;
	static inline var Y = 72.0;
	static inline var W = 900.0;
	static inline var BANNER_H = 100.0;
	static inline var SUB_H = 38.0;
	static inline var ROW_H = 38.0;
	static inline var PAD = 12.0;
	static inline var MAX_ROWS = 10;
	/** The whole menu is drawn at this size, growing from its top-left corner. */
	public static inline var SCALE = 2.25;

	static inline var BANNER = 0x1B4F8A;
	static inline var SUB_BG = 0x000000;
	static inline var ROW_BG = 0x000000;
	static inline var HIGHLIGHT = 0xF0F0F0;
	static inline var TEXT = 0xF0F0F0;
	static inline var TEXT_DARK = 0x101010;
	static inline var SUB_TEXT = 0x8FB4E0;

	var bg:Shape;
	var title:TextField;
	var sub:TextField;
	var counter:TextField;
	var labels:Array<TextField> = [];
	var details:Array<TextField> = [];
	var description:TextField;
	var regular:String;
	var bold:String;


	public function new() {
		super();
		Font.registerFont(MenuFont);
		Font.registerFont(MenuFontBold);
		regular = new MenuFont().fontName;
		bold = new MenuFontBold().fontName;
		bg = new Shape();
		addChild(bg);
		title = text(bold, 40, TEXT, TextFormatAlign.CENTER);
		sub = text(regular, 18, SUB_TEXT, TextFormatAlign.LEFT);
		counter = text(regular, 18, SUB_TEXT, TextFormatAlign.RIGHT);
		for (i in 0...MAX_ROWS) {
			labels.push(text(regular, 19, TEXT, TextFormatAlign.LEFT));
			details.push(text(regular, 19, TEXT, TextFormatAlign.RIGHT));
		}
		description = text(regular, 17, TEXT, TextFormatAlign.LEFT);
		description.wordWrap = true;
		description.multiline = true;
		scaleX = scaleY = SCALE;
		// The game draws this movie one stage pixel to one screen pixel of its UI (3840x2160 on the
		// Series X 4K path), so 1920x1080 is only the top-left quarter. Centred for 3840x2160: left
		// edge 1414, top 430 (menu ~1013 wide, ~1300 tall at SCALE 2.25). On a 1920x1080 UI it would be
		// off screen. menu.gfx/menu.swf were patched to these values in place (two doubles appended
		// to the pool), as Haxe isn't installed on the machine that made this change.
		x = 746.0;
		y = 268.0;
		visible = false;
	}

	function text(font:String, size:Int, color:Int, align:TextFormatAlign):TextField {
		var t = new TextField();
		t.embedFonts = true;
		t.selectable = false;
		t.defaultTextFormat = new TextFormat(font, size, color, null, null, null, null, null, align);
		addChild(t);
		return t;
	}

	function place(t:TextField, x:Float, y:Float, w:Float, h:Float, s:String, ?color:Int) {
		t.x = x;
		t.y = y;
		t.width = w;
		t.height = h;
		t.text = s;
		if (color != null) t.textColor = color;
	}

	function rect(x:Float, y:Float, w:Float, h:Float, color:Int, alpha:Float) {
		bg.graphics.beginFill(color, alpha);
		bg.graphics.drawRect(x, y, w, h);
		bg.graphics.endFill();
	}

	/**
	 * Shows the menu.
	 * - `rows`: one row per line; each line is `kind \t label \t detail`, kind being `a` (action),
	 *   `s` (submenu), `0` / `1` (toggle off / on).
	 * - `highlighted`: index into `rows`, or -1.
	 * - `search`: the search text, or null for a page without a search field.
	 */
	@:keep public function viper_set(titleText:String, search:String, counterText:String, rows:String, highlighted:Int,
			descriptionText:String):Bool {
		bg.graphics.clear();
		var y = Y;
		rect(X, y, W, BANNER_H, BANNER, 1.0);
		place(title, X, y + (BANNER_H - 50) / 2, W, 54, titleText);
		y += BANNER_H;

		rect(X, y, W, SUB_H, SUB_BG, 1.0);
		var subText = search == null ? "" : "Search: " + search + "_";
		place(sub, X + PAD, y + 8, W - 2 * PAD - 90, SUB_H, subText);
		place(counter, X + W - PAD - 90, y + 8, 90, SUB_H, counterText);
		y += SUB_H;

		var lines = rows == null || rows == "" ? [] : rows.split("\n");
		for (i in 0...MAX_ROWS) {
			var on = i < lines.length;
			labels[i].visible = on;
			details[i].visible = on;
			if (!on) continue;
			var f = lines[i].split("\t");
			var kind = f[0];
			var hi = i == highlighted;
			var color = hi ? TEXT_DARK : TEXT;
			rect(X, y, W, ROW_H, hi ? HIGHLIGHT : ROW_BG, hi ? 1.0 : 0.6);
			var right = switch (kind) {
				case "s": "›";
				case "0", "1": "";
				default: f.length > 2 ? f[2] : "";
			}
			place(labels[i], X + PAD, y + 7, W - 2 * PAD - 312, ROW_H, f.length > 1 ? f[1] : "", color);
			place(details[i], X + W - PAD - 300, y + 7, 300, ROW_H, right, color);
			if (kind == "0" || kind == "1") {
				// Check box on the right.
				var bx = X + W - PAD - 20, by = y + 9;
				rect(bx, by, 20, 20, color, 1.0);
				rect(bx + 2, by + 2, 16, 16, hi ? HIGHLIGHT : 0x202020, 1.0);
				if (kind == "1") rect(bx + 5, by + 5, 10, 10, color, 1.0);
			}
			y += ROW_H;
		}
		if (lines.length == 0) {
			rect(X, y, W, ROW_H, ROW_BG, 0.6);
			labels[0].visible = true;
			place(labels[0], X + PAD, y + 7, W - 2 * PAD, ROW_H, "No matches", TEXT);
			y += ROW_H;
		}

		var hasDescription = descriptionText != null && descriptionText != "";
		description.visible = hasDescription;
		if (hasDescription) {
			y += 4;
			rect(X, y, W, 4, BANNER, 1.0);
			place(description, X + PAD, y + 10, W - 2 * PAD, 60, descriptionText);
			description.autoSize = TextFieldAutoSize.LEFT;
			rect(X, y + 4, W, description.height + 14, ROW_BG, 0.6);
		}
		visible = true;
		return true;
	}

	@:keep public function viper_hide():Bool {
		visible = false;
		return true;
	}
}

/** Entry point: the movie's root is Haxe's boot clip, so the menu is added to it. */
class Menu {
	static function main() {
		// The movie's root is Haxe's boot clip: put the menu on it and publish the two entry points
		// there, as `root.viper_set` / `root.viper_hide` (fields MenuBuild adds to it).
		var m = new MenuView();
		var root:Dynamic = flash.Lib.current;
		root.addChild(m);
		root.viper_set = m.viper_set;
		root.viper_hide = m.viper_hide;
		#if viper_preview_main
		m.viper_set("VIper", null, "1/2", "s\tSpawn vehicle\t\n1\tInvincible\t", 0, "Pick a vehicle to spawn next to you.");
		#elseif viper_preview_spawn
		m.viper_set("Spawn vehicle", "ban", "2/4",
			"a\tBanshee\tBravado\na\tBanshee 900R\tBravado\na\tBanshee GTS\tBravado\na\tBandito\tBF", 1, "");
		#end
	}
}
