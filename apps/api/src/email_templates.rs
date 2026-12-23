pub fn render_email_html(
    eyebrow: &str,
    heading: &str,
    body_html: &str,
    cta: Option<(&str, &str)>,
    footer_note: &str,
) -> String {
    let cta_html = match cta {
        Some((label, url)) => format!(
            r#"<p style="margin:24px 0 20px;"><a href="{url}" style="display:inline-block;padding:12px 22px;border-radius:8px;background:#0d7c66;color:#ffffff;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;font-size:14px;font-weight:600;text-decoration:none;">{label}</a></p>"#
        ),
        None => String::new(),
    };
    format!(
        r#"<!doctype html>
<html lang="en">
<body style="margin:0;padding:24px;background:#f3f2ec;color:#16231f;font-family:-apple-system,BlinkMacSystemFont,'Segoe UI',Roboto,sans-serif;">
  <table role="presentation" width="100%" cellspacing="0" cellpadding="0" style="max-width:560px;margin:0 auto;background:#ffffff;border:1px solid #e1dfd5;border-radius:12px;overflow:hidden;">
    <tr>
      <td style="padding:24px 28px 18px;border-bottom:1px solid #eceae1;background:#ffffff;">
        <img src="cid:newtonbotics-logo.jpg" alt="NewtonBotics" width="180" style="display:block;height:auto;border:0;max-width:180px;" />
      </td>
    </tr>
    <tr>
      <td style="padding:24px 28px 28px;">
        <p style="margin:0 0 8px;font-size:11px;font-weight:700;letter-spacing:0.14em;color:#0d7c66;text-transform:uppercase;">{eyebrow}</p>
        <h1 style="margin:0 0 14px;font-size:22px;line-height:1.25;color:#16231f;">{heading}</h1>
        <div style="font-size:14px;line-height:1.6;color:#33413d;">{body_html}</div>
        {cta_html}
        <p style="margin:20px 0 0;padding-top:16px;border-top:1px solid #eceae1;font-size:12px;line-height:1.5;color:#62706b;">{footer_note}</p>
      </td>
    </tr>
  </table>
</body>
</html>"#
    )
}
