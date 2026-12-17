from django.db import migrations, models


class Migration(migrations.Migration):
    dependencies = [
        ("k8s", "0001_initial"),
    ]

    operations = [
        migrations.AlterField(
            model_name="k8scluster",
            name="environment",
            field=models.CharField(
                blank=True,
                choices=[("dev", "DEV"), ("test", "TEST"), ("staging", "STAGING"), ("prod", "PROD")],
                default="",
                max_length=16,
            ),
        ),
    ]
