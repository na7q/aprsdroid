package org.aprsdroid.app

import android.app.Activity
import android.content.Context
import android.os.Bundle
import android.text.Editable
import android.text.TextWatcher
import android.util.TypedValue
import android.view.MenuItem
import android.view.View
import android.view.ViewGroup
import android.widget.AbsListView
import android.widget.BaseAdapter
import android.widget.EditText
import android.widget.GridView
import android.widget.ImageView
import org.aprsdroid.app.settings.R

class PrefSymbolAct : Activity(), TextWatcher {
    private lateinit var overlay: EditText
    private lateinit var preview: SymbolView
    private lateinit var prefs: PrefsWrapper
    private var chosen = DEFAULT_SYMBOL

    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        setContentView(R.layout.prefsymbol)
        val ui = ActivityUi(this, object : LoadingIndicator {
            override fun onStartLoading() = Unit
            override fun onStopLoading() = Unit
        })
        SectionNavigation.attachSettingsNavigation(this, ui, mainSettings = false)
        actionBar?.apply {
            setDisplayShowHomeEnabled(false)
            setDisplayHomeAsUpEnabled(true)
        }
        overlay = findViewById(R.id.overlay) as EditText
        preview = findViewById(R.id.symbol) as SymbolView
        prefs = PrefsWrapper(this)
        (findViewById(R.id.gridview) as GridView).apply {
            adapter = SymbolAdapter(this@PrefSymbolAct)
            setOnItemClickListener { _, view, _, _ -> select((view as SymbolView).getSymbol()) }
        }
        findViewById<View>(R.id.ok).setOnClickListener {
            prefs.set("symbol", chosen)
            finish()
        }
        chosen = prefs.getString("symbol", DEFAULT_SYMBOL)?.takeIf { it.length == 2 } ?: DEFAULT_SYMBOL
        if (chosen[0] != '/' && chosen[0] != '\\') overlay.setText(chosen[0].toString())
        overlay.addTextChangedListener(this)
        select(chosen)
    }

    override fun onOptionsItemSelected(item: MenuItem): Boolean {
        if (item.itemId == android.R.id.home) {
            finish()
            return true
        }
        return super.onOptionsItemSelected(item)
    }

    private fun select(symbol: String) {
        val canOverlay = symbol[0] != '/' && symbol[1] in OVERLAYABLE
        overlay.isEnabled = canOverlay
        val letter = overlay.text.toString()
        chosen = if (canOverlay && letter.length == 1) letter + symbol[1] else symbol
        preview.setSymbol(chosen)
    }

    override fun afterTextChanged(text: Editable?) = select("\\${chosen[1]}")
    override fun beforeTextChanged(text: CharSequence?, start: Int, count: Int, after: Int) {}
    override fun onTextChanged(text: CharSequence?, start: Int, before: Int, count: Int) {}

    internal class SymbolAdapter(private val context: Context) : BaseAdapter() {
        override fun getCount() = 190
        override fun getItem(position: Int): String = "/\\"[position / 95].toString() +
            ('!' + position % 95)
        override fun getItemId(position: Int) = position.toLong()
        override fun getView(position: Int, convertView: View?, parent: ViewGroup): View {
            val symbol = convertView as? SymbolView ?: SymbolView(context, null).apply {
                val size = TypedValue.applyDimension(TypedValue.COMPLEX_UNIT_DIP, 48f,
                    context.resources.displayMetrics).toInt()
                layoutParams = AbsListView.LayoutParams(size, size)
                scaleType = ImageView.ScaleType.CENTER_INSIDE
            }
            return symbol.apply { setSymbol(getItem(position)) }
        }
    }

    private companion object {
        const val DEFAULT_SYMBOL = "/$"
        const val OVERLAYABLE = "#&0>A^_acnsuvz"
    }
}
